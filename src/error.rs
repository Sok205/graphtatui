//! Domain error type shared by the storage, import, and query layers.
//!
//! Replaces the previous `Box<dyn std::error::Error>` returns so callers can
//! match on the kind of failure (a missing column family is a corrupt/old store;
//! a `NotFound` is benign) and so every error message is consistent. The CLI
//! boundary (`main.rs`) keeps `Box<dyn Error>` and relies on the automatic
//! upcast from `GraphError`.

use thiserror::Error;

/// Anything that can go wrong reading, importing, or querying the graph store.
#[derive(Debug, Error)]
pub enum GraphError {
    /// A RocksDB operation failed.
    #[error("rocksdb: {0}")]
    Db(#[from] rocksdb::Error),

    /// (De)serialization of a stored value failed — usually a schema mismatch.
    #[error("serialization: {0}")]
    Serde(#[from] bincode::Error),

    /// Parsing the input dataset failed.
    #[error("csv: {0}")]
    Csv(#[from] csv::Error),

    /// I/O failure (reading the input file, clearing the store, …).
    #[error("io: {0}")]
    Io(#[from] std::io::Error),

    /// A required column family is absent — the store is corrupt or predates a
    /// schema change. Carries the family name.
    #[error("column family '{0}' not found (corrupt or outdated store?)")]
    MissingColumnFamily(&'static str),

    /// A required record was not present where one was expected.
    #[error("not found: {0}")]
    NotFound(String),

    /// The operation conflicts with existing data (e.g. rename target exists).
    #[error("{0}")]
    Conflict(String),

    /// A configuration / dataset-mapping problem reported as a message.
    #[error("config: {0}")]
    Config(String),
}

/// Configuration and ingest helpers report `String` errors; treat them as
/// configuration problems.
impl From<String> for GraphError {
    fn from(msg: String) -> Self {
        GraphError::Config(msg)
    }
}

/// Convenience alias for results in the storage/query layer.
pub type Result<T> = std::result::Result<T, GraphError>;
