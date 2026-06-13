use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct NodeId(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TripleId(pub u64);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Triple {
    pub id: TripleId,
    pub source: NodeId,
    pub target: NodeId,
    pub relation: String,
    pub relation_label: String,
    pub dimension: Option<String>,
    pub source_label: String,
    pub target_label: String,
    pub sentence: String,
    pub source_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Edge {
    pub triple_id: TripleId,
    pub target: NodeId,
    pub relation: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct NodeDegree {
    pub successor_count: u32,
    pub predecessor_count: u32,
    pub unique_neighbor_count: u32,
}

impl NodeDegree {
    pub fn neighbor_count(&self) -> u32 { self.unique_neighbor_count }
}

/// Separator byte for composite keys (e.g. node_id + SEP + triple_id)
pub const KEY_SEPARATOR: u8 = 0x00;

#[derive(Debug, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub node1: String,
    pub relation: String,
    pub node2: String,
    #[serde(rename = "node1;label")]
    pub node1_label: String,
    #[serde(rename = "node2;label")]
    pub node2_label: String,
    #[serde(rename = "relation;label")]
    pub relation_label: String,
    #[serde(rename = "relation;dimension")]
    pub relation_dimension: Option<String>,
    pub source: String,
    pub sentence: String,
}

pub const DIRECTION_OUTGOING: u8 = 0u8;
pub const DIRECTION_INCOMING: u8 = 1u8;

/// Normalized, format-agnostic triple produced by the ingest resolver from one
/// row of an arbitrary tabular dataset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawTriple {
    pub source: String,
    pub relation: String,
    pub target: String,
    pub source_label: Option<String>,
    pub target_label: Option<String>,
    pub relation_label: Option<String>,
    /// Extra column values folded into the triple id hash (in config order).
    pub dedup_values: Vec<String>,
}
