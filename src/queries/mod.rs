//! Query functions for the graph database.
//!
//! Each query takes a reference to `GraphRepository` and operates on the
//! RocksDB column families defined in `crate::db`.

use crate::db;
use crate::db::{
    CF_DEGREES, CF_METADATA, CF_NODES, CF_PREDECESSORS, CF_RELATION_INDEX, CF_SUCCESSORS,
    CF_TRIPLES, GraphRepository,
};
use crate::error::GraphError;
use crate::models::{
    DIRECTION_INCOMING, DIRECTION_OUTGOING, Edge, KEY_SEPARATOR, NodeDegree, NodeId, Triple,
    TripleId,
};
use std::collections::{HashMap, HashSet, VecDeque};

/// Strongly-typed query names.
///
/// Adding a new query requires:
/// 1. A new variant here
/// 2. A `"slug"` arm in `TryFrom<&str>`
/// 3. The variant in the `Debug`/`Display` impl (or derive Display)
/// 4. A dispatch arm in `main.rs` `run_query()`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Query {
    Successors,
    CountSuccessors,
    Predecessors,
    CountPredecessors,
    Neighbors,
    CountNeighbors,
    Grandchildren,
    Grandparents,
    CountNodes,
    CountNoSuccessors,
    CountNoPredecessors,
    MostNeighbors,
    CountSingleNeighbor,
    Rename,
    FindSimilar,
    Related,
    DebugNodes,
    DebugKeys,
}

pub fn resolve_node_id(input: &str) -> String {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return trimmed.to_string();
    }
    if trimmed.starts_with('/') {
        return trimmed.to_string();
    }
    // Bare Wikidata-style ID (P123 / Q42).
    let bytes = trimmed.as_bytes();
    if matches!(bytes[0], b'P' | b'Q')
        && bytes.len() > 1
        && bytes[1..].iter().all(|b| b.is_ascii_digit())
    {
        return trimmed.to_string();
    }
    // Identifiers
    if trimmed.contains(":") {
        return trimmed.to_string();
    }
    trimmed.to_string()
}

impl std::convert::TryFrom<&str> for Query {
    type Error = String;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        match value {
            "1" | "successors" => Ok(Query::Successors),
            "2" | "count-successors" => Ok(Query::CountSuccessors),
            "3" | "predecessors" => Ok(Query::Predecessors),
            "4" | "count-predecessors" => Ok(Query::CountPredecessors),
            "5" | "neighbors" => Ok(Query::Neighbors),
            "6" | "count-neighbors" => Ok(Query::CountNeighbors),
            "7" | "grandchildren" => Ok(Query::Grandchildren),
            "8" | "grandparents" => Ok(Query::Grandparents),
            "9" | "count-nodes" => Ok(Query::CountNodes),
            "10" | "count-no-successors" => Ok(Query::CountNoSuccessors),
            "11" | "count-no-predecessors" => Ok(Query::CountNoPredecessors),
            "12" | "most-neighbors" => Ok(Query::MostNeighbors),
            "13" | "count-single-neighbor" => Ok(Query::CountSingleNeighbor),
            "14" | "rename" => Ok(Query::Rename),
            "15" | "similar" => Ok(Query::FindSimilar),
            "16" | "related" => Ok(Query::Related),
            "debug-nodes" => Ok(Query::DebugNodes),
            "debug-keys" => Ok(Query::DebugKeys),
            other => Err(format!(
                "Unknown query: {}\nAvailable: successors, count-successors, debug-nodes, debug-keys",
                other
            )),
        }
    }
}

pub fn find_successors(repo: &GraphRepository, node_id: &str) -> Result<Vec<Edge>, GraphError> {
    let cf = repo
        .db_handle()
        .cf_handle(CF_SUCCESSORS)
        .ok_or(GraphError::MissingColumnFamily(CF_SUCCESSORS))?;

    let mut prefix_bytes: Vec<u8> = node_id.as_bytes().to_vec();
    prefix_bytes.push(KEY_SEPARATOR);

    let iter = repo.db_handle().iterator_cf(
        cf,
        rocksdb::IteratorMode::From(&prefix_bytes, rocksdb::Direction::Forward),
    );

    let mut seen_targets = std::collections::HashMap::new();
    for item in iter {
        let (key, value_bytes) = item?;

        if !key.starts_with(&prefix_bytes) {
            break;
        }
        let edge: Edge = bincode::deserialize(&value_bytes)?;
        seen_targets.entry(edge.target.0.clone()).or_insert(edge);
    }

    Ok(seen_targets.into_values().collect())
}

pub fn count_successors(repo: &GraphRepository, node_id: &str) -> Result<u64, GraphError> {
    let successors: Vec<Edge> = find_successors(repo, node_id)?;
    let count: usize = successors.len();
    Ok(count as u64)
}

pub fn find_predecessors(repo: &GraphRepository, node_id: &str) -> Result<Vec<Edge>, GraphError> {
    let cf = repo
        .db_handle()
        .cf_handle(CF_PREDECESSORS)
        .ok_or(GraphError::MissingColumnFamily(CF_PREDECESSORS))?;

    let mut prefix_bytes: Vec<u8> = node_id.as_bytes().to_vec();
    prefix_bytes.push(KEY_SEPARATOR);

    let iter = repo.db_handle().iterator_cf(
        cf,
        rocksdb::IteratorMode::From(&prefix_bytes, rocksdb::Direction::Forward),
    );

    let mut seen_targets = std::collections::HashMap::new();
    for item in iter {
        let (key, value_bytes) = item?;

        if !key.starts_with(&prefix_bytes) {
            break;
        }

        let edge: Edge = bincode::deserialize(&value_bytes)?;
        seen_targets.entry(edge.target.0.clone()).or_insert(edge);
    }
    Ok(seen_targets.into_values().collect())
}

pub fn count_predecessors(repo: &GraphRepository, node_id: &str) -> Result<u64, GraphError> {
    let predecessors: Vec<Edge> = find_predecessors(repo, node_id)?;
    let count: usize = predecessors.len();
    Ok(count as u64)
}

pub fn find_neighbors(repo: &GraphRepository, node_id: &str) -> Result<Vec<Edge>, GraphError> {
    let successors = find_successors(repo, node_id)?;
    let predecessors = find_predecessors(repo, node_id)?;

    let mut seen_targets = std::collections::HashSet::new();
    let mut neighbors = Vec::new();

    for edge in successors.into_iter().chain(predecessors) {
        if seen_targets.insert(edge.target.0.clone()) {
            neighbors.push(edge);
        }
    }

    Ok(neighbors)
}

pub fn count_neighbors(repo: &GraphRepository, node_id: &str) -> Result<u64, GraphError> {
    let neighbors: Vec<Edge> = find_neighbors(repo, node_id)?;
    let neighbors_count: usize = neighbors.len();
    Ok(neighbors_count as u64)
}

pub fn find_grandchildren(repo: &GraphRepository, node_id: &str) -> Result<Vec<Edge>, GraphError> {
    let dir_successors = find_successors(repo, node_id)?;
    let mut seen_targets = std::collections::HashMap::new();

    for child in dir_successors {
        let child_successors: Vec<Edge> = find_successors(repo, &child.target.0.clone())?;
        for successor in child_successors {
            seen_targets
                .entry(successor.target.0.clone())
                .or_insert(successor);
        }
    }
    Ok(seen_targets.into_values().collect())
}

pub fn find_grandparents(repo: &GraphRepository, node_id: &str) -> Result<Vec<Edge>, GraphError> {
    let dir_predecessors = find_predecessors(repo, node_id)?;
    let mut seen_targets = std::collections::HashMap::new();

    for parent in dir_predecessors {
        let parent_predecessors: Vec<Edge> = find_predecessors(repo, &parent.target.0.clone())?;
        for predecessor in parent_predecessors {
            seen_targets
                .entry(predecessor.target.0.clone())
                .or_insert(predecessor);
        }
    }
    Ok(seen_targets.into_values().collect())
}

pub fn count_nodes(repo: &GraphRepository) -> Result<u64, GraphError> {
    let cf = repo
        .db_handle()
        .cf_handle(db::CF_METADATA)
        .ok_or(GraphError::MissingColumnFamily(CF_METADATA))?;
    let key: Vec<u8> = repo
        .db_handle()
        .get_cf(cf, b"total_nodes")?
        .ok_or(GraphError::NotFound("total_nodes".into()))?;
    let value: u64 = bincode::deserialize(&key)?;
    Ok(value)
}
pub fn count_no_successors(repo: &GraphRepository) -> Result<u64, GraphError> {
    let cf = repo
        .db_handle()
        .cf_handle(CF_DEGREES)
        .ok_or(GraphError::MissingColumnFamily(CF_DEGREES))?;

    let iter = repo
        .db_handle()
        .iterator_cf(cf, rocksdb::IteratorMode::Start);

    let mut count = 0;
    for item in iter {
        let (_, value) = item?;
        let node_degree: NodeDegree = bincode::deserialize(&value)?;
        if node_degree.successor_count == 0 {
            count += 1;
        }
    }
    Ok(count)
}

pub fn count_no_predecessors(repo: &GraphRepository) -> Result<u64, GraphError> {
    let cf = repo
        .db_handle()
        .cf_handle(CF_DEGREES)
        .ok_or(GraphError::MissingColumnFamily(CF_DEGREES))?;

    let iter = repo
        .db_handle()
        .iterator_cf(cf, rocksdb::IteratorMode::Start);

    let mut count: u64 = 0;
    for item in iter {
        let (_, value) = item?;
        let node_degree: NodeDegree = bincode::deserialize(&value)?;
        if node_degree.predecessor_count == 0 {
            count += 1;
        }
    }
    Ok(count)
}

pub fn most_neighbors(repo: &GraphRepository) -> Result<Vec<String>, GraphError> {
    let cf = repo
        .db_handle()
        .cf_handle(CF_DEGREES)
        .ok_or(GraphError::MissingColumnFamily(CF_DEGREES))?;

    let iter = repo
        .db_handle()
        .iterator_cf(cf, rocksdb::IteratorMode::Start);

    let mut max_count: Option<u32> = None;
    let mut nodes = Vec::<String>::new();

    for item in iter {
        let (key, value) = item?;
        let node_degree: NodeDegree = bincode::deserialize(&value)?;
        let node_id = String::from_utf8_lossy(&key);

        match max_count {
            None => {
                max_count = Some(node_degree.neighbor_count());
                nodes.push(node_id.to_string());
            }
            Some(m) if node_degree.neighbor_count() > m => {
                nodes.clear();
                nodes.push(node_id.to_string());
                max_count = Some(node_degree.neighbor_count());
            }
            Some(m) if node_degree.neighbor_count() == m => {
                nodes.push(node_id.to_string());
            }
            _ => {}
        }
    }
    Ok(nodes)
}

pub fn count_single_neighbor(repo: &GraphRepository) -> Result<u64, GraphError> {
    let cf = repo
        .db_handle()
        .cf_handle(CF_DEGREES)
        .ok_or(GraphError::MissingColumnFamily(CF_DEGREES))?;

    let iter = repo
        .db_handle()
        .iterator_cf(cf, rocksdb::IteratorMode::Start);

    let mut count: u64 = 0;
    for item in iter {
        let (_, value) = item?;
        let node_degree: NodeDegree = bincode::deserialize(&value)?;
        if node_degree.neighbor_count() == 1 {
            count += 1;
        }
    }
    Ok(count)
}

pub fn rename(
    repo: &GraphRepository,
    old_node_id: &str,
    new_node_id: &str,
    new_node_label: &str,
) -> Result<(), GraphError> {
    let db = repo.db_handle();
    let cf_nodes = db
        .cf_handle(CF_NODES)
        .ok_or(GraphError::MissingColumnFamily(CF_NODES))?;

    if old_node_id == new_node_id {
        db.put_cf(
            cf_nodes,
            new_node_id.as_bytes(),
            bincode::serialize(&new_node_label.to_string())?,
        )?;
        return Ok(());
    }

    if db.get_cf(cf_nodes, new_node_id.as_bytes())?.is_some() {
        return Err(GraphError::Conflict(format!(
            "new_node_id '{new_node_id}' already exists"
        )));
    }

    let cf_successors = db
        .cf_handle(CF_SUCCESSORS)
        .ok_or(GraphError::MissingColumnFamily(CF_SUCCESSORS))?;
    let cf_predecessors = db
        .cf_handle(CF_PREDECESSORS)
        .ok_or(GraphError::MissingColumnFamily(CF_PREDECESSORS))?;
    let cf_triples = db
        .cf_handle(db::CF_TRIPLES)
        .ok_or(GraphError::MissingColumnFamily(CF_TRIPLES))?;
    let cf_relation_index = db
        .cf_handle(CF_RELATION_INDEX)
        .ok_or(GraphError::MissingColumnFamily(CF_RELATION_INDEX))?;
    let cf_degrees = db
        .cf_handle(CF_DEGREES)
        .ok_or(GraphError::MissingColumnFamily(CF_DEGREES))?;

    let mut prefix: Vec<u8> = old_node_id.as_bytes().to_vec();
    prefix.push(KEY_SEPARATOR);

    let mut triple_ids: HashSet<TripleId> = HashSet::new();
    for cf in [cf_successors, cf_predecessors] {
        let iter = db.iterator_cf(
            cf,
            rocksdb::IteratorMode::From(&prefix, rocksdb::Direction::Forward),
        );
        for item in iter {
            let (key, value) = item?;
            if !key.starts_with(&prefix) {
                break;
            }
            let edge: Edge = bincode::deserialize(&value)?;
            triple_ids.insert(edge.triple_id);
        }
    }

    let mut batch = rocksdb::WriteBatch::default();

    for triple_id in triple_ids {
        let triple_key = bincode::serialize(&triple_id)?;
        let value = match db.get_cf(cf_triples, &triple_key)? {
            Some(v) => v,
            None => continue,
        };
        let triple: Triple = bincode::deserialize(&value)?;

        let source_old = triple.source.0 == old_node_id;
        let target_old = triple.target.0 == old_node_id;

        let new_source_id = if source_old {
            new_node_id.to_string()
        } else {
            triple.source.0.clone()
        };
        let new_target_id = if target_old {
            new_node_id.to_string()
        } else {
            triple.target.0.clone()
        };
        let new_source_label = if source_old {
            new_node_label.to_string()
        } else {
            triple.source_label.clone()
        };
        let new_target_label = if target_old {
            new_node_label.to_string()
        } else {
            triple.target_label.clone()
        };

        let mut old_succ_key = Vec::new();
        old_succ_key.extend_from_slice(triple.source.0.as_bytes());
        old_succ_key.push(KEY_SEPARATOR);
        old_succ_key.extend_from_slice(&triple_key);
        batch.delete_cf(cf_successors, &old_succ_key);

        let mut old_pred_key = Vec::new();
        old_pred_key.extend_from_slice(triple.target.0.as_bytes());
        old_pred_key.push(KEY_SEPARATOR);
        old_pred_key.extend_from_slice(&triple_key);
        batch.delete_cf(cf_predecessors, &old_pred_key);

        let mut old_ri_out = Vec::new();
        old_ri_out.extend_from_slice(triple.source.0.as_bytes());
        old_ri_out.push(KEY_SEPARATOR);
        old_ri_out.extend_from_slice(triple.relation.as_bytes());
        old_ri_out.push(KEY_SEPARATOR);
        old_ri_out.extend_from_slice(triple.target.0.as_bytes());
        batch.delete_cf(cf_relation_index, &old_ri_out);

        let mut old_ri_in = Vec::new();
        old_ri_in.extend_from_slice(triple.target.0.as_bytes());
        old_ri_in.push(KEY_SEPARATOR);
        old_ri_in.extend_from_slice(triple.relation.as_bytes());
        old_ri_in.push(KEY_SEPARATOR);
        old_ri_in.extend_from_slice(triple.source.0.as_bytes());
        batch.delete_cf(cf_relation_index, &old_ri_in);

        let new_triple = Triple {
            id: triple_id,
            source: NodeId(new_source_id.clone()),
            target: NodeId(new_target_id.clone()),
            relation: triple.relation.clone(),
            relation_label: triple.relation_label.clone(),
            dimension: triple.dimension.clone(),
            source_label: new_source_label,
            target_label: new_target_label,
            sentence: triple.sentence.clone(),
            source_text: triple.source_text.clone(),
        };
        batch.put_cf(cf_triples, &triple_key, bincode::serialize(&new_triple)?);

        let mut new_succ_key = Vec::new();
        new_succ_key.extend_from_slice(new_source_id.as_bytes());
        new_succ_key.push(KEY_SEPARATOR);
        new_succ_key.extend_from_slice(&triple_key);
        let new_succ_edge = Edge {
            triple_id,
            target: NodeId(new_target_id.clone()),
            relation: triple.relation.clone(),
        };
        batch.put_cf(
            cf_successors,
            new_succ_key,
            bincode::serialize(&new_succ_edge)?,
        );

        let mut new_pred_key = Vec::new();
        new_pred_key.extend_from_slice(new_target_id.as_bytes());
        new_pred_key.push(KEY_SEPARATOR);
        new_pred_key.extend_from_slice(&triple_key);
        let new_pred_edge = Edge {
            triple_id,
            target: NodeId(new_source_id.clone()),
            relation: triple.relation.clone(),
        };
        batch.put_cf(
            cf_predecessors,
            new_pred_key,
            bincode::serialize(&new_pred_edge)?,
        );

        let mut new_ri_out = Vec::new();
        new_ri_out.extend_from_slice(new_source_id.as_bytes());
        new_ri_out.push(KEY_SEPARATOR);
        new_ri_out.extend_from_slice(triple.relation.as_bytes());
        new_ri_out.push(KEY_SEPARATOR);
        new_ri_out.extend_from_slice(new_target_id.as_bytes());
        batch.put_cf(
            cf_relation_index,
            new_ri_out,
            bincode::serialize(&DIRECTION_OUTGOING)?,
        );

        let mut new_ri_in = Vec::new();
        new_ri_in.extend_from_slice(new_target_id.as_bytes());
        new_ri_in.push(KEY_SEPARATOR);
        new_ri_in.extend_from_slice(triple.relation.as_bytes());
        new_ri_in.push(KEY_SEPARATOR);
        new_ri_in.extend_from_slice(new_source_id.as_bytes());
        batch.put_cf(
            cf_relation_index,
            new_ri_in,
            bincode::serialize(&DIRECTION_INCOMING)?,
        );
    }

    batch.delete_cf(cf_nodes, old_node_id.as_bytes());
    batch.put_cf(
        cf_nodes,
        new_node_id.as_bytes(),
        bincode::serialize(&new_node_label.to_string())?,
    );

    if let Some(value) = db.get_cf(cf_degrees, old_node_id.as_bytes())? {
        batch.delete_cf(cf_degrees, old_node_id.as_bytes());
        batch.put_cf(cf_degrees, new_node_id.as_bytes(), value);
    }

    db.write(batch)?;
    Ok(())
}

pub fn find_similar(repo: &GraphRepository, node_id: &str) -> Result<Vec<String>, GraphError> {
    let cf = repo
        .db_handle()
        .cf_handle(CF_RELATION_INDEX)
        .ok_or(GraphError::MissingColumnFamily(CF_RELATION_INDEX))?;

    let mut prefix_bytes: Vec<u8> = node_id.as_bytes().to_vec();
    prefix_bytes.push(KEY_SEPARATOR);

    let iter = repo.db_handle().iterator_cf(
        cf,
        rocksdb::IteratorMode::From(&prefix_bytes, rocksdb::Direction::Forward),
    );

    let mut seen = std::collections::HashSet::new();
    for item in iter {
        let (key, _) = item?;

        if !key.starts_with(&prefix_bytes) {
            break;
        }

        let remaining = &key[prefix_bytes.len()..];
        if let Some(sep_pos) = remaining.iter().position(|&b| b == KEY_SEPARATOR) {
            let relation = &remaining[..sep_pos];
            let other_id = &remaining[sep_pos + 1..];

            let mut second_prefix = Vec::new();
            second_prefix.extend_from_slice(other_id);
            second_prefix.push(KEY_SEPARATOR);
            second_prefix.extend_from_slice(relation);
            second_prefix.push(KEY_SEPARATOR);

            let next_iter = repo.db_handle().iterator_cf(
                cf,
                rocksdb::IteratorMode::From(&second_prefix, rocksdb::Direction::Forward),
            );

            for item in next_iter {
                let (inner_key, _) = item?;

                if !inner_key.starts_with(&second_prefix) {
                    break;
                }

                let similar_node =
                    String::from_utf8_lossy(&inner_key[second_prefix.len()..]).to_string();
                if similar_node == node_id {
                    continue;
                }

                seen.insert(similar_node);
            }
        }
    }

    Ok(seen.into_iter().collect())
}

pub fn check_relation(
    repo: &GraphRepository,
    node_id1: &str,
    node_id2: &str,
) -> Result<Option<Vec<String>>, GraphError> {
    if node_id1 == node_id2 {
        return Ok(Some(vec![node_id1.to_string()]));
    }

    let mut parent_fwd: HashMap<String, Option<String>> = HashMap::new();
    let mut parent_bwd: HashMap<String, Option<String>> = HashMap::new();
    let mut queue_fwd: VecDeque<String> = VecDeque::new();
    let mut queue_bwd: VecDeque<String> = VecDeque::new();

    parent_fwd.insert(node_id1.to_string(), None);
    parent_bwd.insert(node_id2.to_string(), None);
    queue_fwd.push_back(node_id1.to_string());
    queue_bwd.push_back(node_id2.to_string());

    let reconstruct = |meet: &str,
                       parent_fwd: &HashMap<String, Option<String>>,
                       parent_bwd: &HashMap<String, Option<String>>|
     -> Vec<String> {
        let mut left: Vec<String> = Vec::new();
        let mut cur = Some(meet.to_string());
        while let Some(n) = cur {
            cur = parent_fwd.get(&n).cloned().flatten();
            left.push(n);
        }
        left.reverse();

        let mut right: Vec<String> = Vec::new();
        let mut cur = parent_bwd.get(meet).cloned().flatten();
        while let Some(n) = cur {
            right.push(n.clone());
            cur = parent_bwd.get(&n).cloned().flatten();
        }
        left.extend(right);
        left
    };

    let expand = |queue: &mut VecDeque<String>,
                  visited: &mut HashMap<String, Option<String>>,
                  other: &HashMap<String, Option<String>>|
     -> Result<Option<String>, GraphError> {
        let layer_size = queue.len();
        for _ in 0..layer_size {
            let current = match queue.pop_front() {
                Some(n) => n,
                None => break,
            };
            for neighbor in find_neighbors(repo, &current)? {
                let next = neighbor.target.0;
                if visited.contains_key(&next) {
                    continue;
                }
                visited.insert(next.clone(), Some(current.clone()));
                if other.contains_key(&next) {
                    return Ok(Some(next));
                }
                queue.push_back(next);
            }
        }
        Ok(None)
    };

    while !queue_fwd.is_empty() && !queue_bwd.is_empty() {
        if queue_fwd.len() <= queue_bwd.len() {
            if let Some(meet) = expand(&mut queue_fwd, &mut parent_fwd, &parent_bwd)? {
                return Ok(Some(reconstruct(&meet, &parent_fwd, &parent_bwd)));
            }
        } else if let Some(meet) = expand(&mut queue_bwd, &mut parent_bwd, &parent_fwd)? {
            return Ok(Some(reconstruct(&meet, &parent_fwd, &parent_bwd)));
        }
    }

    Ok(None)
}

/// Undirected neighbours of `node_id` reachable via exactly `relation`, read
/// from the `relation_index` CF as a `node\0relation\0` prefix scan. No new
/// index and no full-edge scan — just a tighter prefix than the unfiltered case.
pub fn neighbors_by_relation(
    repo: &GraphRepository,
    node_id: &str,
    relation: &str,
) -> Result<Vec<String>, GraphError> {
    let cf = repo
        .db_handle()
        .cf_handle(CF_RELATION_INDEX)
        .ok_or(GraphError::MissingColumnFamily(CF_RELATION_INDEX))?;

    let mut prefix = node_id.as_bytes().to_vec();
    prefix.push(KEY_SEPARATOR);
    prefix.extend_from_slice(relation.as_bytes());
    prefix.push(KEY_SEPARATOR);

    let iter = repo.db_handle().iterator_cf(
        cf,
        rocksdb::IteratorMode::From(&prefix, rocksdb::Direction::Forward),
    );

    let mut out = Vec::new();
    for item in iter {
        let (key, _) = item?;
        if !key.starts_with(&prefix) {
            break;
        }
        out.push(String::from_utf8_lossy(&key[prefix.len()..]).to_string());
    }
    Ok(out)
}

/// Neighbours of `node` via `relation` in a single direction. The relation index
/// stores both directions under `node\0relation\0other` keys (the value byte is
/// the direction), so this keeps only entries matching `outgoing`:
/// `DIRECTION_OUTGOING` = `node → other` (successor), `DIRECTION_INCOMING` =
/// `other → node` (predecessor).
pub fn neighbors_by_relation_dir(
    repo: &GraphRepository,
    node_id: &str,
    relation: &str,
    outgoing: bool,
) -> Result<Vec<String>, GraphError> {
    collect_neighbors_by_relation_dir(repo, node_id, relation, outgoing, None)
}

/// Like [`neighbors_by_relation_dir`] but stops after `limit` matches — used to
/// cheaply sample a few member names for a collapsed super-node's label without
/// scanning a mega-hub's entire relation group.
pub fn sample_neighbors_by_relation_dir(
    repo: &GraphRepository,
    node_id: &str,
    relation: &str,
    outgoing: bool,
    limit: usize,
) -> Result<Vec<String>, GraphError> {
    collect_neighbors_by_relation_dir(repo, node_id, relation, outgoing, Some(limit))
}

fn collect_neighbors_by_relation_dir(
    repo: &GraphRepository,
    node_id: &str,
    relation: &str,
    outgoing: bool,
    limit: Option<usize>,
) -> Result<Vec<String>, GraphError> {
    let cf = repo
        .db_handle()
        .cf_handle(CF_RELATION_INDEX)
        .ok_or(GraphError::MissingColumnFamily(CF_RELATION_INDEX))?;

    let mut prefix = node_id.as_bytes().to_vec();
    prefix.push(KEY_SEPARATOR);
    prefix.extend_from_slice(relation.as_bytes());
    prefix.push(KEY_SEPARATOR);

    let want = if outgoing {
        DIRECTION_OUTGOING
    } else {
        DIRECTION_INCOMING
    };

    let iter = repo.db_handle().iterator_cf(
        cf,
        rocksdb::IteratorMode::From(&prefix, rocksdb::Direction::Forward),
    );

    let mut out = Vec::new();
    for item in iter {
        let (key, value) = item?;
        if !key.starts_with(&prefix) {
            break;
        }
        let dir: u8 = bincode::deserialize(&value).unwrap_or(DIRECTION_OUTGOING);
        if dir == want {
            out.push(String::from_utf8_lossy(&key[prefix.len()..]).to_string());
            if limit.is_some_and(|l| out.len() >= l) {
                break;
            }
        }
    }
    Ok(out)
}

/// Breadth-first traversal following only `relation` edges, returning the nodes
/// reachable at exactly `distance` hops (the generic replacement for the old
/// synonym/antonym distance queries). The start node is excluded from results.
pub fn traverse(
    repo: &GraphRepository,
    node_id: &str,
    relation: &str,
    distance: u64,
) -> Result<Vec<String>, GraphError> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut frontier: Vec<String> = vec![node_id.to_string()];
    seen.insert(node_id.to_string());

    for _ in 0..distance {
        let mut next = Vec::new();
        for n in &frontier {
            for nb in neighbors_by_relation(repo, n, relation)? {
                if seen.insert(nb.clone()) {
                    next.push(nb);
                }
            }
        }
        frontier = next;
        if frontier.is_empty() {
            break;
        }
    }

    Ok(frontier.into_iter().filter(|n| n != node_id).collect())
}

pub fn debug_list_nodes(repo: &GraphRepository, limit: usize) -> Result<(), GraphError> {
    let cf = repo
        .db_handle()
        .cf_handle(CF_NODES)
        .ok_or(GraphError::MissingColumnFamily(CF_NODES))?;

    let iter = repo
        .db_handle()
        .iterator_cf(cf, rocksdb::IteratorMode::Start);

    println!("\n=== First {} nodes in 'nodes' CF ===", limit);
    for item in iter.take(limit) {
        let (key, value) = item?;
        let node_id = String::from_utf8_lossy(&key);
        let label: String = bincode::deserialize(&value).unwrap_or_default();
        println!("  {} -> {}", node_id, label);
    }
    Ok(())
}

pub fn debug_successors_keys(repo: &GraphRepository, limit: usize) -> Result<(), GraphError> {
    let cf = repo
        .db_handle()
        .cf_handle(CF_SUCCESSORS)
        .ok_or(GraphError::MissingColumnFamily(CF_SUCCESSORS))?;

    let iter = repo
        .db_handle()
        .iterator_cf(cf, rocksdb::IteratorMode::Start);

    println!("\n=== First {} raw keys in 'successors' CF ===", limit);
    for item in iter.take(limit) {
        let (key, _) = item?;
        if let Some(sep_pos) = key.iter().position(|&b| b == KEY_SEPARATOR) {
            let node_part = String::from_utf8_lossy(&key[..sep_pos]);
            println!(
                "  node_id: {:<20} | full key bytes: {:?}",
                node_part,
                &key[..sep_pos + 1]
            );
        } else {
            println!("  (no separator found) | key bytes: {:?}", key);
        }
    }
    Ok(())
}

/// Load every node as an `(id, label)` pair from the `nodes` CF, for the fuzzy
/// finder. One full scan; labels fall back to the id when empty.
pub fn load_all_nodes(repo: &GraphRepository) -> Result<Vec<(String, String)>, GraphError> {
    let cf = repo
        .db_handle()
        .cf_handle(CF_NODES)
        .ok_or(GraphError::MissingColumnFamily(CF_NODES))?;
    let iter = repo
        .db_handle()
        .iterator_cf(cf, rocksdb::IteratorMode::Start);
    let mut out = Vec::new();
    for item in iter {
        let (key, value) = item?;
        let id = String::from_utf8_lossy(&key).to_string();
        let label: String = bincode::deserialize(&value).unwrap_or_default();
        out.push((id, label));
    }
    Ok(out)
}

pub fn get_node_label(repo: &GraphRepository, node_id: &str) -> Option<String> {
    let cf = repo.db_handle().cf_handle(CF_NODES)?;
    let value = repo.db_handle().get_cf(cf, node_id.as_bytes()).ok()??;
    let label: String = bincode::deserialize(&value).ok()?;
    (!label.is_empty()).then_some(label)
}

/// Degree counts for a node, read directly from `CF_DEGREES`.
///
/// A single point lookup — used as the hub guard before expanding, so a
/// high-degree node can be detected without scanning all of its edges.
pub fn get_degree(repo: &GraphRepository, node_id: &str) -> Option<NodeDegree> {
    let cf = repo.db_handle().cf_handle(CF_DEGREES)?;
    let value = repo.db_handle().get_cf(cf, node_id.as_bytes()).ok()??;
    bincode::deserialize(&value).ok()
}

/// Per-relation count of distinct out- and in-neighbours for one node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelationCounts {
    pub relation: String,
    /// Distinct successors reached via this relation.
    pub out: u64,
    /// Distinct predecessors reached via this relation.
    pub in_: u64,
}

/// Full per-relation breakdown for a node: for every relation type incident to
/// the node, the number of distinct out- and in-neighbours. Two ordered prefix
/// scans (successors + predecessors), bucketing distinct targets per relation —
/// so a target linked via two relations counts under each.
pub fn relation_breakdown(
    repo: &GraphRepository,
    node_id: &str,
) -> Result<Vec<RelationCounts>, GraphError> {
    let out = distinct_targets_by_relation(repo, CF_SUCCESSORS, node_id)?;
    let inc = distinct_targets_by_relation(repo, CF_PREDECESSORS, node_id)?;

    let mut relations: HashMap<String, (u64, u64)> = HashMap::new();
    for (rel, targets) in out {
        relations.entry(rel).or_default().0 = targets.len() as u64;
    }
    for (rel, targets) in inc {
        relations.entry(rel).or_default().1 = targets.len() as u64;
    }

    Ok(relations
        .into_iter()
        .map(|(relation, (out, in_))| RelationCounts { relation, out, in_ })
        .collect())
}

/// Scan one adjacency CF for `node_id`, grouping distinct neighbour targets by
/// relation. Unlike [`find_successors`] (which keeps one edge per target), this
/// keeps a target under every relation it is reached through.
fn distinct_targets_by_relation(
    repo: &GraphRepository,
    cf_name: &str,
    node_id: &str,
) -> Result<HashMap<String, HashSet<String>>, GraphError> {
    let cf = repo
        .db_handle()
        .cf_handle(cf_name)
        .ok_or(GraphError::MissingColumnFamily("adjacency"))?;

    let mut prefix_bytes: Vec<u8> = node_id.as_bytes().to_vec();
    prefix_bytes.push(KEY_SEPARATOR);

    let iter = repo.db_handle().iterator_cf(
        cf,
        rocksdb::IteratorMode::From(&prefix_bytes, rocksdb::Direction::Forward),
    );

    let mut by_relation: HashMap<String, HashSet<String>> = HashMap::new();
    for item in iter {
        let (key, value_bytes) = item?;
        if !key.starts_with(&prefix_bytes) {
            break;
        }
        let edge: Edge = bincode::deserialize(&value_bytes)?;
        by_relation
            .entry(edge.relation)
            .or_default()
            .insert(edge.target.0);
    }
    Ok(by_relation)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::connect_to_db;
    use crate::models::{DIRECTION_INCOMING, DIRECTION_OUTGOING};

    fn succ_key(src: &str, tid: u64) -> Vec<u8> {
        let mut k = src.as_bytes().to_vec();
        k.push(KEY_SEPARATOR);
        k.extend_from_slice(&bincode::serialize(&TripleId(tid)).unwrap());
        k
    }

    fn rel_key(node: &str, relation: &str, other: &str) -> Vec<u8> {
        let mut k = node.as_bytes().to_vec();
        k.push(KEY_SEPARATOR);
        k.extend_from_slice(relation.as_bytes());
        k.push(KEY_SEPARATOR);
        k.extend_from_slice(other.as_bytes());
        k
    }

    /// Seed relation_index with a small typed graph:
    /// a -IsA-> b ; a -PartOf-> c ; b -IsA-> d  (both directions stored).
    fn rel_fixture(tag: &str) -> GraphRepository {
        let path = std::env::temp_dir().join(format!("gt-rel-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        let db = connect_to_db(path.to_str().unwrap()).unwrap();
        {
            let ri = db.cf_handle(CF_RELATION_INDEX).unwrap();
            for (s, r, t) in [
                ("a", "/r/IsA", "b"),
                ("a", "/r/PartOf", "c"),
                ("b", "/r/IsA", "d"),
            ] {
                db.put_cf(
                    ri,
                    rel_key(s, r, t),
                    bincode::serialize(&DIRECTION_OUTGOING).unwrap(),
                )
                .unwrap();
                db.put_cf(
                    ri,
                    rel_key(t, r, s),
                    bincode::serialize(&DIRECTION_INCOMING).unwrap(),
                )
                .unwrap();
            }
        }
        GraphRepository::new(db)
    }

    #[test]
    fn neighbors_by_relation_filters_to_one_relation() {
        let repo = rel_fixture("nbr");
        let isa = neighbors_by_relation(&repo, "a", "/r/IsA").unwrap();
        assert_eq!(isa, vec!["b".to_string()]);
        let partof = neighbors_by_relation(&repo, "a", "/r/PartOf").unwrap();
        assert_eq!(partof, vec!["c".to_string()]);
        assert!(
            neighbors_by_relation(&repo, "a", "/r/Missing")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn neighbors_by_relation_dir_filters_by_direction() {
        let repo = rel_fixture("nbrdir");
        // b -IsA-> d (out), a -IsA-> b means b has incoming IsA from a.
        let out = neighbors_by_relation_dir(&repo, "b", "/r/IsA", true).unwrap();
        assert_eq!(out, vec!["d".to_string()]);
        let inc = neighbors_by_relation_dir(&repo, "b", "/r/IsA", false).unwrap();
        assert_eq!(inc, vec!["a".to_string()]);
        // a has an outgoing IsA (to b) but no incoming IsA.
        assert_eq!(
            neighbors_by_relation_dir(&repo, "a", "/r/IsA", true).unwrap(),
            vec!["b".to_string()]
        );
        assert!(
            neighbors_by_relation_dir(&repo, "a", "/r/IsA", false)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn traverse_follows_single_relation_to_distance() {
        let repo = rel_fixture("trav");
        let d1 = traverse(&repo, "a", "/r/IsA", 1).unwrap();
        assert_eq!(d1, vec!["b".to_string()]);
        let d2 = traverse(&repo, "a", "/r/IsA", 2).unwrap();
        assert_eq!(d2, vec!["d".to_string()]);
        // PartOf has no distance-2 chain from a.
        assert!(traverse(&repo, "a", "/r/PartOf", 2).unwrap().is_empty());
    }

    /// Build a throwaway RocksDB in the temp dir, seeded so node "a" has five
    /// successors (b..f) and a stored degree. Each test uses a unique `tag` so
    /// the parallel test runner never opens the same DB twice.
    fn fixture(tag: &str) -> GraphRepository {
        let path = std::env::temp_dir().join(format!("db2-qtest-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        let db = connect_to_db(path.to_str().unwrap()).unwrap();
        {
            let cf_succ = db.cf_handle(CF_SUCCESSORS).unwrap();
            for (tid, tgt) in [(1u64, "b"), (2, "c"), (3, "d"), (4, "e"), (5, "f")] {
                let edge = Edge {
                    triple_id: TripleId(tid),
                    target: NodeId(tgt.into()),
                    relation: "/r/RelatedTo".into(),
                };
                db.put_cf(
                    cf_succ,
                    succ_key("a", tid),
                    bincode::serialize(&edge).unwrap(),
                )
                .unwrap();
            }
            let cf_deg = db.cf_handle(CF_DEGREES).unwrap();
            let deg = NodeDegree {
                successor_count: 5,
                predecessor_count: 0,
                unique_neighbor_count: 5,
            };
            db.put_cf(cf_deg, b"a", bincode::serialize(&deg).unwrap())
                .unwrap();
        }
        GraphRepository::new(db)
    }

    #[test]
    fn get_degree_reads_stored_degree() {
        let repo = fixture("deg");
        let deg = get_degree(&repo, "a").expect("degree present");
        assert_eq!(deg.successor_count, 5);
        assert_eq!(deg.unique_neighbor_count, 5);
    }

    #[test]
    fn get_degree_missing_node_is_none() {
        let repo = fixture("degmiss");
        assert!(get_degree(&repo, "zzz").is_none());
    }

    /// Fixture where "a" has two outgoing relations (IsA: b,c; PartOf: d) and one
    /// incoming relation (HasA: e -> a). Edges stored in successors/predecessors.
    fn breakdown_fixture(tag: &str) -> GraphRepository {
        let path = std::env::temp_dir().join(format!("gt-brk-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        let db = connect_to_db(path.to_str().unwrap()).unwrap();
        {
            let cf_succ = db.cf_handle(CF_SUCCESSORS).unwrap();
            for (tid, rel, tgt) in [
                (1u64, "/r/IsA", "b"),
                (2, "/r/IsA", "c"),
                (3, "/r/PartOf", "d"),
            ] {
                let edge = Edge {
                    triple_id: TripleId(tid),
                    target: NodeId(tgt.into()),
                    relation: rel.into(),
                };
                db.put_cf(
                    cf_succ,
                    succ_key("a", tid),
                    bincode::serialize(&edge).unwrap(),
                )
                .unwrap();
            }
            // Predecessor edge: e -HasA-> a, stored under a's predecessor prefix
            // with the edge target pointing back at the neighbour ("e").
            let cf_pred = db.cf_handle(CF_PREDECESSORS).unwrap();
            let edge = Edge {
                triple_id: TripleId(4),
                target: NodeId("e".into()),
                relation: "/r/HasA".into(),
            };
            db.put_cf(
                cf_pred,
                succ_key("a", 4),
                bincode::serialize(&edge).unwrap(),
            )
            .unwrap();
        }
        GraphRepository::new(db)
    }

    #[test]
    fn relation_breakdown_counts_distinct_neighbours_per_relation() {
        let repo = breakdown_fixture("brk");
        let mut rows = relation_breakdown(&repo, "a").unwrap();
        rows.sort_by(|x, y| x.relation.cmp(&y.relation));
        assert_eq!(
            rows,
            vec![
                RelationCounts {
                    relation: "/r/HasA".into(),
                    out: 0,
                    in_: 1
                },
                RelationCounts {
                    relation: "/r/IsA".into(),
                    out: 2,
                    in_: 0
                },
                RelationCounts {
                    relation: "/r/PartOf".into(),
                    out: 1,
                    in_: 0
                },
            ]
        );
    }

    #[test]
    fn relation_breakdown_empty_for_isolated_node() {
        let repo = breakdown_fixture("brkiso");
        assert!(relation_breakdown(&repo, "zzz").unwrap().is_empty());
    }
}
