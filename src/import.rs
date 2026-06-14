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
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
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
        println!("Peak label_map:    {} entries", self.peak_label_map_len);
        println!("Peak degree_map:   {} entries", self.peak_degree_map_len);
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

/// Keep the shortest non-empty label seen for a node, matching the canonical
/// "shortest label wins" rule. With no label column, the id stays its own label.
fn update_label(label_map: &mut HashMap<String, String>, id: &str, label: Option<&str>) {
    if id.is_empty() {
        return;
    }
    let entry = label_map.entry(id.to_string()).or_default();
    if let Some(label) = label
        && !label.is_empty()
        && (entry.is_empty() || label.len() < entry.len())
    {
        *entry = label.to_string();
    }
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

    let mut batch = WriteBatch::default();
    let mut label_map: HashMap<String, String> = HashMap::default();
    let mut successor_map: HashMap<String, HashSet<String>> = HashMap::default();
    let mut predecessor_map: HashMap<String, HashSet<String>> = HashMap::default();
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
                "[{:>7.1}s] rows={} rps={:.0} labels={} degrees={}",
                elapsed,
                stats.rows_parsed,
                rps,
                label_map.len(),
                successor_map.len()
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

        successor_map
            .entry(raw.source.clone())
            .or_default()
            .insert(raw.target.clone());
        predecessor_map
            .entry(raw.target.clone())
            .or_default()
            .insert(raw.source.clone());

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

        update_label(&mut label_map, &raw.source, raw.source_label.as_deref());
        update_label(&mut label_map, &raw.target, raw.target_label.as_deref());

        row_counter += 1;
        if row_counter % BATCH_SIZE == 0 {
            stats.peak_label_map_len = stats.peak_label_map_len.max(label_map.len());
            stats.peak_degree_map_len = stats.peak_degree_map_len.max(successor_map.len());
            let w = Instant::now();
            db.write_opt(batch, &write_opts)?;
            stats.write_time += w.elapsed();
            stats.batches_written += 1;
            batch = WriteBatch::default();
            row_counter = 0;
        }
    }

    let all_nodes: HashSet<&String> = successor_map.keys().chain(predecessor_map.keys()).collect();
    for node_id in all_nodes {
        let empty = HashSet::new();
        let succs = successor_map.get(node_id).unwrap_or(&empty);
        let preds = predecessor_map.get(node_id).unwrap_or(&empty);
        let unique_neighbor_count = succs.union(preds).count() as u32;
        let degree = NodeDegree {
            successor_count: successor_map.get(node_id).map_or(0, |s| s.len() as u32),
            predecessor_count: predecessor_map.get(node_id).map_or(0, |s| s.len() as u32),
            unique_neighbor_count,
        };

        let value = bincode::serialize(&degree)?;
        batch.put_cf(cf_degrees, node_id.as_bytes(), value);
    }

    for (node_id, label) in label_map.iter() {
        let key = node_id.as_bytes();
        let value = bincode::serialize(&label)?;
        batch.put_cf(cf_nodes, key, value);
    }

    let key = b"total_nodes";
    let value = bincode::serialize(&(label_map.len() as u64))?;
    batch.put_cf(cf_metadata, key, value);

    let w = Instant::now();
    db.write_opt(batch, &write_opts)?;
    stats.write_time += w.elapsed();
    stats.batches_written += 1;
    db.flush()?;

    stats.peak_label_map_len = stats.peak_label_map_len.max(label_map.len());
    stats.peak_degree_map_len = stats.peak_degree_map_len.max(successor_map.len());
    stats.unique_nodes = label_map.len() as u64;
    stats.total_elapsed = start.elapsed();

    Ok(stats)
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
