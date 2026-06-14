use rocksdb::{ColumnFamilyDescriptor, DB, MergeOperands, Options};
use std::sync::Arc;

/// Default store path, used only by the ignored real-DB smoke/repro tests; live
/// runs take the path from the dataset config (`db_path`).
#[allow(dead_code)]
pub const ROCKS_DB_PATH: &str = "./data/rocksdb";

pub const CF_NODES: &str = "nodes";
pub const CF_TRIPLES: &str = "triples";
pub const CF_SUCCESSORS: &str = "successors";
pub const CF_PREDECESSORS: &str = "predecessors";
pub const CF_DEGREES: &str = "degrees";
pub const CF_RELATION_INDEX: &str = "relation_index";
pub const CF_METADATA: &str = "metadata";

pub const CF_NAMES: &[&str] = &[
    CF_NODES,
    CF_TRIPLES,
    CF_SUCCESSORS,
    CF_PREDECESSORS,
    CF_DEGREES,
    CF_RELATION_INDEX,
    CF_METADATA,
];

fn create_cf_descriptors() -> Vec<ColumnFamilyDescriptor> {
    CF_NAMES
        .iter()
        .map(|name| {
            let mut cf_opts = Options::default();
            cf_opts.prepare_for_bulk_load();
            // `nodes` stores `id -> label`. A merge operator lets import write
            // labels with `merge_cf` (no in-RAM label map), keeping the shortest
            // non-empty label seen — the canonical "shortest label wins" rule.
            if *name == CF_NODES {
                cf_opts.set_merge_operator_associative("shortest_label", shortest_label_merge);
            }
            ColumnFamilyDescriptor::new(*name, cf_opts)
        })
        .collect()
}

/// Associative merge for the `nodes` CF: collapse the existing value and all
/// queued operands (each a bincode-encoded `String` label) to the shortest
/// non-empty one. An all-empty set stays `""` so the node id still gets a row
/// (the explorer enumerates nodes from this CF).
fn shortest_label_merge(
    _key: &[u8],
    existing: Option<&[u8]>,
    operands: &MergeOperands,
) -> Option<Vec<u8>> {
    let mut best: Option<String> = existing.and_then(|b| bincode::deserialize::<String>(b).ok());
    for op in operands.iter() {
        if let Ok(cand) = bincode::deserialize::<String>(op) {
            best = Some(pick_shorter_label(best, cand));
        }
    }
    bincode::serialize(&best.unwrap_or_default()).ok()
}

/// Keep the shorter non-empty label, mirroring import's `update_label` rule.
fn pick_shorter_label(current: Option<String>, candidate: String) -> String {
    match current {
        None => candidate,
        Some(cur) => {
            if !candidate.is_empty() && (cur.is_empty() || candidate.len() < cur.len()) {
                candidate
            } else {
                cur
            }
        }
    }
}

pub fn connect_to_db(path: &str) -> Result<DB, rocksdb::Error> {
    let mut opts = Options::default();
    opts.create_if_missing(true);
    opts.create_missing_column_families(true);
    opts.enable_statistics();
    opts.prepare_for_bulk_load();

    let cf_descriptors = create_cf_descriptors();
    DB::open_cf_descriptors(&opts, path, cf_descriptors)
}

pub fn connect_read_optimized(path: &str) -> Result<DB, rocksdb::Error> {
    let opts = Options::default();
    let existing = DB::list_cf(&opts, path)?;
    let cf_descriptors: Vec<ColumnFamilyDescriptor> = existing
        .iter()
        .map(|name| ColumnFamilyDescriptor::new(name, Options::default()))
        .collect();
    DB::open_cf_descriptors(&opts, path, cf_descriptors)
}

/// Cloning shares the same underlying database handle (cheap `Arc` bump), so a
/// clone can be moved onto a worker thread for background loads.
#[derive(Clone)]
pub struct GraphRepository {
    db: Arc<DB>,
}

impl GraphRepository {
    pub fn new(db: DB) -> Self {
        Self { db: Arc::new(db) }
    }

    /// Accessor for the underlying database handle.
    pub fn db_handle(&self) -> &DB {
        &self.db
    }
}

#[cfg(test)]
mod tests {
    use super::pick_shorter_label;

    #[test]
    fn shortest_non_empty_label_wins() {
        // First value sticks (even empty, so the node id gets a row).
        assert_eq!(pick_shorter_label(None, "".into()), "");
        // A non-empty label replaces an empty one.
        assert_eq!(pick_shorter_label(Some("".into()), "cat".into()), "cat");
        // The shorter non-empty label wins.
        assert_eq!(
            pick_shorter_label(Some("kitten".into()), "cat".into()),
            "cat"
        );
        assert_eq!(
            pick_shorter_label(Some("cat".into()), "kitten".into()),
            "cat"
        );
        // An empty candidate never displaces a real label.
        assert_eq!(pick_shorter_label(Some("cat".into()), "".into()), "cat");
    }
}
