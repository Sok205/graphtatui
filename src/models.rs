use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct NodeId(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TripleId(pub u64);

/// Top bit of a [`TripleId`], reserved to namespace *synthetic* ids (minted by
/// the explorer for aggregated super-node edges) away from *real* ids (minted at
/// import). Real ids clear this bit; synthetic ids set it — so the two id spaces
/// are provably disjoint and a synthetic edge can never dedup/overwrite a real
/// one. Real ids keep the low 63 bits (negligible extra collision risk).
pub const SYNTHETIC_ID_BIT: u64 = 1 << 63;

impl TripleId {
    /// A real (import-time) id: the hash with the synthetic bit cleared.
    pub fn real(hash: u64) -> TripleId {
        TripleId(hash & !SYNTHETIC_ID_BIT)
    }

    /// A synthetic (explorer-minted) id: the hash with the synthetic bit set.
    pub fn synthetic(hash: u64) -> TripleId {
        TripleId(hash | SYNTHETIC_ID_BIT)
    }

    /// Whether this id was minted synthetically by the explorer (top bit set).
    /// Part of the id's public contract; current call sites only need
    /// `real`/`synthetic`, so this is allowed to be otherwise unused.
    #[allow(dead_code)]
    pub fn is_synthetic(&self) -> bool {
        self.0 & SYNTHETIC_ID_BIT != 0
    }
}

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
    pub fn neighbor_count(&self) -> u32 {
        self.unique_neighbor_count
    }
}

/// Separator byte for composite keys (e.g. node_id + SEP + triple_id)
pub const KEY_SEPARATOR: u8 = 0x00;

pub const DIRECTION_OUTGOING: u8 = 0u8;
pub const DIRECTION_INCOMING: u8 = 1u8;

#[cfg(test)]
mod id_tests {
    use super::*;

    #[test]
    fn real_and_synthetic_id_spaces_are_disjoint() {
        // Even when both start from the same hash, namespacing keeps them apart.
        let h = 0xdead_beef_cafe_f00d;
        let real = TripleId::real(h);
        let synth = TripleId::synthetic(h);
        assert_ne!(real, synth);
        assert!(!real.is_synthetic());
        assert!(synth.is_synthetic());
        // The worst case: a real hash that already has the top bit set must still
        // be classified as real after masking.
        assert!(!TripleId::real(SYNTHETIC_ID_BIT).is_synthetic());
        // And a synthetic id from a low hash must still be flagged synthetic.
        assert!(TripleId::synthetic(1).is_synthetic());
    }
}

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
