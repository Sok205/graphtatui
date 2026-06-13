use crate::db;
use crate::models::{
    DIRECTION_INCOMING, DIRECTION_OUTGOING, Edge, Entry, KEY_SEPARATOR, NodeDegree, NodeId, Triple,
    TripleId,
};
use csv::ReaderBuilder;
use rocksdb::{DB, WriteBatch, WriteOptions};
use std::collections::{HashMap, HashSet};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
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

pub fn import_data(db: &DB, path: &Path) -> Result<ImportStats, Box<dyn std::error::Error>> {
    let mut reader = ReaderBuilder::new()
        .delimiter(b'\t')
        .flexible(true)
        .quoting(false)
        .from_path(path)?;
    let mut batch = WriteBatch::default();
    let mut label_map: HashMap<String, String> = HashMap::default();
    let mut successor_map: HashMap<String, HashSet<String>> = HashMap::default();
    let mut predecessor_map: HashMap<String, HashSet<String>> = HashMap::default();
    let mut row_counter = 0;

    let mut write_opts = WriteOptions::default();
    write_opts.disable_wal(true);

    let mut stats = ImportStats::default();
    let start = Instant::now();

    for record in reader.deserialize::<Entry>() {
        let entry = match record {
            Ok(e) => e,
            Err(_) => {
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
        entry.node1.hash(&mut hasher);
        entry.node2.hash(&mut hasher);
        entry.relation.hash(&mut hasher);
        entry.source.hash(&mut hasher);
        let hash = hasher.finish();
        let triple_id = TripleId(hash);

        let source_id = NodeId(entry.node1.clone());
        let target_id = NodeId(entry.node2.clone());

        let triple = Triple {
            id: triple_id,
            source: source_id.clone(),
            target: target_id.clone(),
            relation: entry.relation.clone(),
            relation_label: entry.relation_label.clone(),
            dimension: entry.relation_dimension.clone(),
            source_label: entry.node1_label.clone(),
            target_label: entry.node2_label.clone(),
            sentence: entry.sentence.clone(),
            source_text: entry.source.clone(),
        };

        // edge direction: edge_node1_node2 node1->node2
        let edge_source_target = Edge {
            triple_id,
            target: target_id.clone(),
            relation: entry.relation.clone(),
        };
        let edge_target_source = Edge {
            triple_id,
            target: source_id.clone(),
            relation: entry.relation.clone(),
        };

        let cf_triples = db.cf_handle(db::CF_TRIPLES).unwrap();
        let key = bincode::serialize(&triple.id)?;
        let value = bincode::serialize(&triple)?;
        batch.put_cf(cf_triples, key, value);

        let cf_successors = db.cf_handle(db::CF_SUCCESSORS).unwrap();
        let mut key = Vec::new();
        key.extend_from_slice(source_id.0.as_bytes());
        key.push(KEY_SEPARATOR);
        key.extend_from_slice(&bincode::serialize(&triple_id)?);
        let value = bincode::serialize(&edge_source_target)?;
        batch.put_cf(cf_successors, key, value);

        let cf_predecessors = db.cf_handle(db::CF_PREDECESSORS).unwrap();
        let mut key = Vec::new();
        key.extend_from_slice(target_id.0.as_bytes());
        key.push(KEY_SEPARATOR);
        key.extend_from_slice(&bincode::serialize(&triple_id)?);
        let value = bincode::serialize(&edge_target_source)?;
        batch.put_cf(cf_predecessors, key, value);

        successor_map
            .entry(entry.node1.clone())
            .or_insert_with(HashSet::new)
            .insert(entry.node2.clone());
        predecessor_map
            .entry(entry.node2.clone())
            .or_insert_with(HashSet::new)
            .insert(entry.node1.clone());

        // source -> target direction
        let cf_relation_index = db.cf_handle(db::CF_RELATION_INDEX).unwrap();
        let mut key = Vec::new();
        key.extend_from_slice(source_id.0.as_bytes());
        key.push(KEY_SEPARATOR);
        key.extend_from_slice(entry.relation.as_bytes());
        key.push(KEY_SEPARATOR);
        key.extend_from_slice(target_id.0.as_bytes());
        let value = bincode::serialize(&DIRECTION_OUTGOING)?;
        batch.put_cf(cf_relation_index, key, value);
        // target -> source direction
        let mut key = Vec::new();
        key.extend_from_slice(target_id.0.as_bytes());
        key.push(KEY_SEPARATOR);
        key.extend_from_slice(entry.relation.as_bytes());
        key.push(KEY_SEPARATOR);
        key.extend_from_slice(source_id.0.as_bytes());
        let value = bincode::serialize(&DIRECTION_INCOMING)?;
        batch.put_cf(cf_relation_index, key, value);

        if !entry.node1.is_empty() {
            let current = label_map
                .entry(entry.node1.clone())
                .or_insert_with(|| entry.node1_label.clone());
            if !entry.node1_label.is_empty()
                && (current.is_empty() || entry.node1_label.len() < current.len())
            {
                *current = entry.node1_label.clone();
            }
        }
        if !entry.node2.is_empty() {
            let current = label_map
                .entry(entry.node2.clone())
                .or_insert_with(|| entry.node2_label.clone());
            if !entry.node2_label.is_empty()
                && (current.is_empty() || entry.node2_label.len() < current.len())
            {
                *current = entry.node2_label.clone();
            }
        }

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

    let cf_degrees = db.cf_handle(db::CF_DEGREES).unwrap();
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
        let cf_nodes = db.cf_handle(db::CF_NODES).unwrap();
        let key = node_id.as_bytes();
        let value = bincode::serialize(&label)?;
        batch.put_cf(cf_nodes, key, value);
    }

    let cf_metadata = db.cf_handle(db::CF_METADATA).unwrap();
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
    use crate::models::Entry;
    use csv::ReaderBuilder;

    const HEADER: &str = "id\tnode1\trelation\tnode2\tnode1;label\tnode2;label\trelation;label\trelation;dimension\tsource\tsentence";

    fn parse_tsv(input: &str) -> (usize, usize) {
        let mut reader = ReaderBuilder::new()
            .delimiter(b'\t')
            .flexible(true)
            .quoting(false)
            .from_reader(input.as_bytes());
        let mut ok = 0;
        let mut err = 0;
        for rec in reader.deserialize::<Entry>() {
            match rec {
                Ok(_) => ok += 1,
                Err(_) => err += 1,
            }
        }
        (ok, err)
    }

    #[test]
    fn all_valid_rows() {
        let input = format!(
            "{HEADER}\n\
             id1\tnA\t/r/Rel\tnB\tlabel A\tlabel B\trel label\t\tsrc\ta sentence\n\
             id2\tnC\t/r/Rel\tnD\tC\tD\trel\t\tsrc\tsent\n"
        );
        assert_eq!(parse_tsv(&input), (2, 0));
    }

    #[test]
    fn row_with_too_few_fields_is_invalid() {
        let input = format!(
            "{HEADER}\n\
             id1\tnA\t/r/Rel\tnB\tlabel A\n"
        );
        assert_eq!(parse_tsv(&input), (0, 1));
    }

    #[test]
    fn single_column_row_is_invalid() {
        let input = format!("{HEADER}\nbroken\n");
        assert_eq!(parse_tsv(&input), (0, 1));
    }

    #[test]
    fn empty_input_has_no_rows() {
        assert_eq!(parse_tsv(""), (0, 0));
    }

    #[test]
    fn header_only_has_no_rows() {
        let input = format!("{HEADER}\n");
        assert_eq!(parse_tsv(&input), (0, 0));
    }

    #[test]
    fn empty_string_fields_are_still_valid() {
        let input = format!("{HEADER}\n\t\t\t\t\t\t\t\t\t\n");
        assert_eq!(parse_tsv(&input), (1, 0));
    }

    #[test]
    fn mixed_valid_and_invalid_rows_counted_separately() {
        let input = format!(
            "{HEADER}\n\
             id1\tnA\t/r/Rel\tnB\tla\tlb\trl\t\tsrc\tsent\n\
             only_one_column\n\
             id2\tnC\t/r/Rel\tnD\tlc\tld\trl\t\tsrc\tsent\n\
             id3\tnE\t/r/Rel\tnF\n\
             id4\tnG\t/r/Rel\tnH\tlg\tlh\trl\t\tsrc\tsent\n"
        );
        assert_eq!(parse_tsv(&input), (3, 2));
    }
}
