use rocksdb::{ColumnFamilyDescriptor, DB, Options};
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
            ColumnFamilyDescriptor::new(*name, cf_opts)
        })
        .collect()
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
