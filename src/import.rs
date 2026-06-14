use crate::config::{DatasetConfig, InputFormat};
use crate::db;
use crate::error::{GraphError, Result};
use crate::ingest::Resolver;
use crate::models::{
    DIRECTION_INCOMING, DIRECTION_OUTGOING, Edge, KEY_SEPARATOR, NodeDegree, NodeId, RawTriple,
    Triple, TripleId,
};
use crate::ntriples::{self, Parsed};
use csv::ReaderBuilder;
use rocksdb::{DB, WriteBatch, WriteOptions};
use std::cmp::Ordering;
use std::collections::HashSet;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::BufRead;
use std::path::Path;
use std::time::{Duration, Instant};

const BATCH_SIZE: usize = 10000;
const PROGRESS_INTERVAL: u64 = 100_000;

#[derive(Debug, Default)]
pub struct ImportStats {
    pub rows_parsed: u64,
    pub rows_failed: u64,
    pub batches_written: u64,
    pub total_elapsed: Duration,
    pub write_time: Duration,
    pub compact_time: Duration,
    pub peak_label_map_len: usize,
    pub peak_degree_map_len: usize,
    pub unique_nodes: u64,
}

impl ImportStats {
    pub fn print_summary(&self) {
        let secs = self.total_elapsed.as_secs_f64();
        let write_secs = self.write_time.as_secs_f64();
        let rows_per_sec = self.rows_parsed as f64 / secs.max(1e-9);
        let compact_secs = self.compact_time.as_secs_f64();
        let total_secs = secs + compact_secs;
        println!("\n=== Import Benchmark ===");
        println!("Import wall time:  {:.2}s", secs);
        println!(
            "  in db.write():    {:.2}s ({:.1}%)",
            write_secs,
            100.0 * write_secs / secs.max(1e-9)
        );
        println!("  other:            {:.2}s", secs - write_secs);
        println!("Compaction time:   {:.2}s", compact_secs);
        println!("Total:             {:.2}s", total_secs);
        println!("Rows parsed:       {}", self.rows_parsed);
        println!("Rows failed:       {}", self.rows_failed);
        println!("Throughput:        {:.0} rows/s", rows_per_sec);
        println!("Batches written:   {}", self.batches_written);
        println!("Unique nodes:      {}", self.unique_nodes);
        println!(
            "Peak 1-node nbrs:  {} (streaming degree pass)",
            self.peak_degree_map_len
        );
    }
}

pub fn compact_all_cfs(db: &DB, stats: &mut ImportStats) {
    let start = Instant::now();
    for name in db::CF_NAMES {
        if let Some(cf) = db.cf_handle(name) {
            println!("compacting {}...", name);
            let t = Instant::now();
            db.compact_range_cf(cf, None::<&[u8]>, None::<&[u8]>);
            println!("  {} done in {:.2}s", name, t.elapsed().as_secs_f64());
        }
    }
    stats.compact_time = start.elapsed();
}

pub fn import_data(db: &DB, cfg: &DatasetConfig) -> Result<ImportStats> {
    let path = Path::new(&cfg.input.path);

    // A stream of normalized triples for the configured format. Each item is
    // `Ok(triple)` or `Err(())` for a row/line that failed to parse; blank and
    // comment lines (N-Triples) are filtered out, not counted as failures.
    // Turtle is parsed up front; its skipped-statement count is folded in below.
    let mut turtle_skipped = 0u64;
    let source: Box<dyn Iterator<Item = std::result::Result<RawTriple, ()>>> =
        match cfg.input.format()? {
            InputFormat::Delimited => {
                let mut reader = ReaderBuilder::new()
                    .delimiter(cfg.delimiter_byte()?)
                    .flexible(true)
                    .quoting(false)
                    .has_headers(cfg.input.has_header)
                    .from_path(path)?;
                let header = if cfg.input.has_header {
                    Some(reader.headers()?.clone())
                } else {
                    None
                };
                let resolver = Resolver::new(cfg, header.as_ref())?;
                Box::new(
                    reader
                        .into_records()
                        .map(move |rec| rec.ok().and_then(|r| resolver.resolve(&r).ok()).ok_or(())),
                )
            }
            InputFormat::NTriples => {
                let file = std::fs::File::open(path)?;
                let reader = std::io::BufReader::new(file);
                Box::new(reader.lines().filter_map(|line| match line {
                    Ok(l) => match ntriples::parse_line(&l) {
                        Parsed::Triple(t) => Some(Ok(*t)),
                        Parsed::Bad => Some(Err(())),
                        Parsed::Skip => None,
                    },
                    Err(_) => Some(Err(())),
                }))
            }
            InputFormat::Turtle => {
                // Turtle statements span lines, so the document is parsed whole.
                let text = std::fs::read_to_string(path)?;
                let (triples, skipped) = crate::turtle::parse(&text);
                turtle_skipped = skipped as u64;
                Box::new(triples.into_iter().map(Ok))
            }
        };

    // Resolve every column-family handle once, up front, rather than per row.
    // A missing family means a corrupt/outdated store — fail cleanly instead of
    // panicking mid-import.
    let cf = |name: &'static str| {
        db.cf_handle(name)
            .ok_or(GraphError::MissingColumnFamily(name))
    };
    let cf_triples = cf(db::CF_TRIPLES)?;
    let cf_successors = cf(db::CF_SUCCESSORS)?;
    let cf_predecessors = cf(db::CF_PREDECESSORS)?;
    let cf_relation_index = cf(db::CF_RELATION_INDEX)?;
    let cf_degrees = cf(db::CF_DEGREES)?;
    let cf_nodes = cf(db::CF_NODES)?;
    let cf_metadata = cf(db::CF_METADATA)?;

    // Streaming import: no in-RAM adjacency or label maps. Edges and labels are
    // written straight through (labels via the `nodes` CF merge operator); node
    // degrees are computed afterward by a bounded-memory merge-join over the
    // sorted adjacency CFs (see `compute_degrees`).
    let mut batch = WriteBatch::default();
    let mut row_counter = 0;

    let mut write_opts = WriteOptions::default();
    write_opts.disable_wal(true);

    let mut stats = ImportStats::default();
    stats.rows_failed += turtle_skipped; // Turtle statements we couldn't parse
    let start = Instant::now();

    for item in source {
        let raw: RawTriple = match item {
            Ok(t) if !t.source.is_empty() && !t.target.is_empty() && !t.relation.is_empty() => t,
            _ => {
                stats.rows_failed += 1;
                continue;
            }
        };
        stats.rows_parsed += 1;

        if stats.rows_parsed % PROGRESS_INTERVAL == 0 {
            let elapsed = start.elapsed().as_secs_f64();
            let rps = stats.rows_parsed as f64 / elapsed.max(1e-9);
            println!(
                "[{:>7.1}s] rows={} rps={:.0}",
                elapsed, stats.rows_parsed, rps
            );
        }

        let mut hasher = DefaultHasher::new();
        raw.source.hash(&mut hasher);
        raw.target.hash(&mut hasher);
        raw.relation.hash(&mut hasher);
        for v in &raw.dedup_values {
            v.hash(&mut hasher);
        }
        let hash = hasher.finish();
        // Real ids clear the synthetic top bit so the explorer's synthetic
        // super-node edge ids can never collide with a real triple id.
        let triple_id = TripleId::real(hash);

        let source_id = NodeId(raw.source.clone());
        let target_id = NodeId(raw.target.clone());

        let triple = Triple {
            id: triple_id,
            source: source_id.clone(),
            target: target_id.clone(),
            relation: raw.relation.clone(),
            relation_label: raw.relation_label.clone().unwrap_or_default(),
            dimension: None,
            source_label: raw.source_label.clone().unwrap_or_default(),
            target_label: raw.target_label.clone().unwrap_or_default(),
            sentence: String::new(),
            source_text: raw.dedup_values.first().cloned().unwrap_or_default(),
        };

        // edge direction: source -> target
        let edge_source_target = Edge {
            triple_id,
            target: target_id.clone(),
            relation: raw.relation.clone(),
        };
        let edge_target_source = Edge {
            triple_id,
            target: source_id.clone(),
            relation: raw.relation.clone(),
        };

        let key = bincode::serialize(&triple.id)?;
        let value = bincode::serialize(&triple)?;
        batch.put_cf(cf_triples, key, value);

        let mut key = Vec::new();
        key.extend_from_slice(source_id.0.as_bytes());
        key.push(KEY_SEPARATOR);
        key.extend_from_slice(&bincode::serialize(&triple_id)?);
        let value = bincode::serialize(&edge_source_target)?;
        batch.put_cf(cf_successors, key, value);

        let mut key = Vec::new();
        key.extend_from_slice(target_id.0.as_bytes());
        key.push(KEY_SEPARATOR);
        key.extend_from_slice(&bincode::serialize(&triple_id)?);
        let value = bincode::serialize(&edge_target_source)?;
        batch.put_cf(cf_predecessors, key, value);

        // source -> target direction
        let mut key = Vec::new();
        key.extend_from_slice(source_id.0.as_bytes());
        key.push(KEY_SEPARATOR);
        key.extend_from_slice(raw.relation.as_bytes());
        key.push(KEY_SEPARATOR);
        key.extend_from_slice(target_id.0.as_bytes());
        let value = bincode::serialize(&DIRECTION_OUTGOING)?;
        batch.put_cf(cf_relation_index, key, value);
        // target -> source direction
        let mut key = Vec::new();
        key.extend_from_slice(target_id.0.as_bytes());
        key.push(KEY_SEPARATOR);
        key.extend_from_slice(raw.relation.as_bytes());
        key.push(KEY_SEPARATOR);
        key.extend_from_slice(source_id.0.as_bytes());
        let value = bincode::serialize(&DIRECTION_INCOMING)?;
        batch.put_cf(cf_relation_index, key, value);

        // Labels stream straight into the `nodes` CF via its merge operator
        // (shortest non-empty wins). Merge for both endpoints every row — even an
        // empty label creates the id's row so the explorer can enumerate it.
        batch.merge_cf(
            cf_nodes,
            source_id.0.as_bytes(),
            bincode::serialize(&raw.source_label.clone().unwrap_or_default())?,
        );
        batch.merge_cf(
            cf_nodes,
            target_id.0.as_bytes(),
            bincode::serialize(&raw.target_label.clone().unwrap_or_default())?,
        );

        row_counter += 1;
        if row_counter % BATCH_SIZE == 0 {
            let w = Instant::now();
            db.write_opt(batch, &write_opts)?;
            stats.write_time += w.elapsed();
            stats.batches_written += 1;
            batch = WriteBatch::default();
            row_counter = 0;
        }
    }

    // Flush the final edge/label batch so the degree pass can read every edge.
    let w = Instant::now();
    db.write_opt(batch, &write_opts)?;
    stats.write_time += w.elapsed();
    stats.batches_written += 1;
    db.flush()?;

    // Degree pass: a merge-join over the sorted `successors`/`predecessors` CFs.
    // Each yields nodes in key order, so we walk both in lockstep and, for each
    // node, hold only that one node's neighbour sets — O(max single-node degree)
    // memory instead of O(edges).
    let (node_count, peak) = compute_degrees(
        db,
        cf_successors,
        cf_predecessors,
        cf_degrees,
        &write_opts,
        &mut stats,
    )?;

    let mut meta = WriteBatch::default();
    meta.put_cf(
        cf_metadata,
        b"total_nodes",
        bincode::serialize(&node_count)?,
    );
    db.write_opt(meta, &write_opts)?;
    db.flush()?;

    stats.peak_label_map_len = 0; // labels stream through the merge operator now
    stats.peak_degree_map_len = peak; // max neighbours held for a single node
    stats.unique_nodes = node_count;
    stats.total_elapsed = start.elapsed();

    Ok(stats)
}

/// Stream `(node, distinct-targets)` groups from an adjacency CF in key order.
/// Each adjacency key is `node_id \0 triple_id`, so entries for one node form a
/// contiguous run; this buffers a one-item lookahead and collects each run's
/// distinct edge targets.
/// A raw key/value pair as yielded by a RocksDB iterator.
type KvPair = (Box<[u8]>, Box<[u8]>);

struct NodeGroups<'a> {
    iter: rocksdb::DBIteratorWithThreadMode<'a, DB>,
    next: Option<KvPair>,
}

impl<'a> NodeGroups<'a> {
    fn new(db: &'a DB, cf: &impl rocksdb::AsColumnFamilyRef) -> Result<Self> {
        let mut iter = db.iterator_cf(cf, rocksdb::IteratorMode::Start);
        let next = iter.next().transpose()?;
        Ok(NodeGroups { iter, next })
    }

    /// The next node and its distinct neighbour set, in ascending node order.
    fn next_group(&mut self) -> Result<Option<(Vec<u8>, HashSet<String>)>> {
        let node = match &self.next {
            Some((k, _)) => node_prefix(k).to_vec(),
            None => return Ok(None),
        };
        let mut targets = HashSet::new();
        while self
            .next
            .as_ref()
            .is_some_and(|(k, _)| node_prefix(k) == node.as_slice())
        {
            let (_, v) = self.next.take().unwrap();
            let edge: Edge = bincode::deserialize(&v)?;
            targets.insert(edge.target.0);
            self.next = self.iter.next().transpose()?;
        }
        Ok(Some((node, targets)))
    }
}

/// The node-id portion of an adjacency key (everything before the first
/// `KEY_SEPARATOR`).
fn node_prefix(key: &[u8]) -> &[u8] {
    match key.iter().position(|&b| b == KEY_SEPARATOR) {
        Some(p) => &key[..p],
        None => key,
    }
}

/// Merge-join the two adjacency CFs into per-node degrees, writing `CF_DEGREES`
/// in batches. Returns `(distinct_node_count, peak_single_node_neighbours)`.
fn compute_degrees(
    db: &DB,
    cf_successors: &impl rocksdb::AsColumnFamilyRef,
    cf_predecessors: &impl rocksdb::AsColumnFamilyRef,
    cf_degrees: &impl rocksdb::AsColumnFamilyRef,
    write_opts: &WriteOptions,
    stats: &mut ImportStats,
) -> Result<(u64, usize)> {
    let mut succ = NodeGroups::new(db, cf_successors)?;
    let mut pred = NodeGroups::new(db, cf_predecessors)?;
    let mut s = succ.next_group()?;
    let mut p = pred.next_group()?;

    let mut node_count = 0u64;
    let mut peak = 0usize;
    let mut batch = WriteBatch::default();
    let empty = HashSet::new();

    loop {
        // Decide which node to emit next: the smaller key, or both when equal.
        let order = match (&s, &p) {
            (None, None) => break,
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (Some((sn, _)), Some((pn, _))) => sn.cmp(pn),
        };
        let (node, succ_set, pred_set) = match order {
            Ordering::Less => {
                let (n, set) = s.take().unwrap();
                s = succ.next_group()?;
                (n, set, empty.clone())
            }
            Ordering::Greater => {
                let (n, set) = p.take().unwrap();
                p = pred.next_group()?;
                (n, empty.clone(), set)
            }
            Ordering::Equal => {
                let (n, ss) = s.take().unwrap();
                let (_, ps) = p.take().unwrap();
                s = succ.next_group()?;
                p = pred.next_group()?;
                (n, ss, ps)
            }
        };

        peak = peak.max(succ_set.len() + pred_set.len());
        let degree = NodeDegree {
            successor_count: succ_set.len() as u32,
            predecessor_count: pred_set.len() as u32,
            unique_neighbor_count: succ_set.union(&pred_set).count() as u32,
        };
        batch.put_cf(cf_degrees, &node, bincode::serialize(&degree)?);
        node_count += 1;

        if node_count.is_multiple_of(BATCH_SIZE as u64) {
            let w = Instant::now();
            db.write_opt(std::mem::take(&mut batch), write_opts)?;
            stats.write_time += w.elapsed();
            stats.batches_written += 1;
        }
    }

    let w = Instant::now();
    db.write_opt(batch, write_opts)?;
    stats.write_time += w.elapsed();
    stats.batches_written += 1;
    Ok((node_count, peak))
}

pub fn dir_size(path: &Path) -> u64 {
    let mut size = 0;
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.flatten() {
            if let Ok(meta) = entry.metadata() {
                if meta.is_file() {
                    size += meta.len();
                } else if meta.is_dir() {
                    size += dir_size(&entry.path());
                }
            }
        }
    }
    size
}

pub fn format_bytes(bytes: u64) -> String {
    const UNITS: &[&str] = &["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    format!("{:.2} {}", v, UNITS[u])
}

#[cfg(test)]
mod tests {
    use crate::config::DatasetConfig;
    use crate::ingest::Resolver;
    use csv::ReaderBuilder;

    const HEADER: &str = "node1\trelation\tnode2\tnode1;label\tnode2;label";

    fn config() -> DatasetConfig {
        toml::from_str(
            r#"
name='t'
db_path='d'
[input]
path='p'
[columns]
source="node1"
relation="relation"
target="node2"
source_label="node1;label"
target_label="node2;label"
"#,
        )
        .unwrap()
    }

    /// Mirror import_data's validity rule: a row counts as valid when it resolves
    /// and source/relation/target are all non-empty. Returns (valid, invalid).
    fn count_rows(input: &str) -> (usize, usize) {
        let cfg = config();
        let mut reader = ReaderBuilder::new()
            .delimiter(b'\t')
            .flexible(true)
            .quoting(false)
            .has_headers(true)
            .from_reader(input.as_bytes());
        let header = reader.headers().unwrap().clone();
        let resolver = Resolver::new(&cfg, Some(&header)).unwrap();
        let mut ok = 0;
        let mut err = 0;
        for rec in reader.records() {
            let valid = rec
                .ok()
                .and_then(|r| resolver.resolve(&r).ok())
                .is_some_and(|t| {
                    !t.source.is_empty() && !t.relation.is_empty() && !t.target.is_empty()
                });
            if valid {
                ok += 1;
            } else {
                err += 1;
            }
        }
        (ok, err)
    }

    #[test]
    fn streaming_import_computes_degrees_and_labels() {
        use crate::db::{GraphRepository, connect_to_db};
        use crate::queries;
        use std::io::Write;

        // a->b, a->c, b->c, d->a. Labels: a seen as "Alpha" then "Alphabet"
        // (shortest wins → "Alpha"); c never labeled.
        let dir = std::env::temp_dir().join(format!("gt-imp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let tsv = dir.join("in.tsv");
        let mut f = std::fs::File::create(&tsv).unwrap();
        writeln!(f, "node1\trelation\tnode2\tnode1;label\tnode2;label").unwrap();
        writeln!(f, "a\t/r/r\tb\tAlpha\tBravo").unwrap();
        writeln!(f, "a\t/r/r\tc\tAlpha\t").unwrap();
        writeln!(f, "b\t/r/r\tc\t\t").unwrap();
        writeln!(f, "d\t/r/r\ta\tD\tAlphabet").unwrap();
        drop(f);

        let cfg: DatasetConfig = toml::from_str(&format!(
            "name='t'\ndb_path='{}'\n[input]\npath='{}'\n[columns]\nsource=\"node1\"\nrelation=\"relation\"\ntarget=\"node2\"\nsource_label=\"node1;label\"\ntarget_label=\"node2;label\"\n",
            dir.join("db").display(),
            tsv.display()
        ))
        .unwrap();

        let db = connect_to_db(dir.join("db").to_str().unwrap()).unwrap();
        let stats = super::import_data(&db, &cfg).unwrap();
        assert_eq!(stats.rows_parsed, 4);
        assert_eq!(stats.unique_nodes, 4);

        let repo = GraphRepository::new(db);
        let deg = |n: &str| queries::get_degree(&repo, n).expect("degree row");

        let a = deg("a");
        assert_eq!(
            (
                a.successor_count,
                a.predecessor_count,
                a.unique_neighbor_count
            ),
            (2, 1, 3)
        );
        let b = deg("b");
        assert_eq!(
            (
                b.successor_count,
                b.predecessor_count,
                b.unique_neighbor_count
            ),
            (1, 1, 2)
        );
        let c = deg("c");
        assert_eq!(
            (
                c.successor_count,
                c.predecessor_count,
                c.unique_neighbor_count
            ),
            (0, 2, 2)
        );
        let d = deg("d");
        assert_eq!(
            (
                d.successor_count,
                d.predecessor_count,
                d.unique_neighbor_count
            ),
            (1, 0, 1)
        );

        // Labels via the merge operator: shortest non-empty wins; unlabeled → None.
        assert_eq!(
            queries::get_node_label(&repo, "a").as_deref(),
            Some("Alpha")
        );
        assert_eq!(
            queries::get_node_label(&repo, "b").as_deref(),
            Some("Bravo")
        );
        assert_eq!(queries::get_node_label(&repo, "c"), None);
        assert_eq!(queries::count_nodes(&repo).unwrap(), 4);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn full_rows_are_valid() {
        let input = format!(
            "{HEADER}\n\
             nA\t/r/Rel\tnB\tlabel A\tlabel B\n\
             nC\t/r/Rel\tnD\tC\tD\n"
        );
        assert_eq!(count_rows(&input), (2, 0));
    }

    #[test]
    fn short_row_still_valid_if_roles_present() {
        // Only source/relation/target present, labels omitted — still a valid triple.
        let input = format!("{HEADER}\nnA\t/r/Rel\tnB\n");
        assert_eq!(count_rows(&input), (1, 0));
    }

    #[test]
    fn row_missing_target_is_invalid() {
        let input = format!("{HEADER}\nnA\t/r/Rel\n");
        assert_eq!(count_rows(&input), (0, 1));
    }

    #[test]
    fn single_column_row_is_invalid() {
        let input = format!("{HEADER}\nbroken\n");
        assert_eq!(count_rows(&input), (0, 1));
    }

    #[test]
    fn all_empty_fields_invalid() {
        let input = format!("{HEADER}\n\t\t\t\t\n");
        assert_eq!(count_rows(&input), (0, 1));
    }

    #[test]
    fn empty_and_header_only_have_no_rows() {
        assert_eq!(count_rows(&format!("{HEADER}\n")), (0, 0));
    }

    #[test]
    fn mixed_valid_and_invalid_rows_counted_separately() {
        let input = format!(
            "{HEADER}\n\
             nA\t/r/Rel\tnB\tla\tlb\n\
             only_one_column\n\
             nC\t/r/Rel\tnD\tlc\tld\n\
             nE\t/r/Rel\n\
             nG\t/r/Rel\tnH\tlg\tlh\n"
        );
        assert_eq!(count_rows(&input), (3, 2));
    }
}
