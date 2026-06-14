//! Relation aggregation ("super-nodes"): when expanding a node would add more
//! than a threshold of neighbours via one relation, that group is represented by
//! a single synthetic super-node instead of N real nodes, keeping high-degree
//! hubs readable. Pure helpers here (grouping decision, synthetic ids, labels);
//! the working-set mutation lives in `mod.rs`.

use super::Dir;
use crate::models::NodeId;
use crate::queries::RelationCounts;

/// A relation contributes a super-node once it exceeds this many neighbours.
pub const SUPER_THRESHOLD: usize = 15;

/// Max individual nodes a single expansion may add before the largest remaining
/// groups are collapsed too — bounds clutter when a node has many medium groups.
pub const INDIVIDUAL_BUDGET: usize = 25;

/// Smallest group worth collapsing to satisfy the budget (collapsing singletons
/// into "▣ ×1" boxes would be worse than just showing them).
const MIN_BUDGET_COLLAPSE: usize = 3;

/// Control-char tag prefixing every synthetic super-node id, so it can never
/// collide with a real (printable) dataset node id.
const SUPER_TAG: &str = "\u{1}super";

/// One per-relation, per-direction neighbour group considered during expansion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupPlan {
    pub relation: String,
    pub outgoing: bool,
    pub count: usize,
}

/// Side metadata for a super-node living in the working set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuperMeta {
    pub parent: NodeId,
    pub relation: String,
    pub outgoing: bool,
    /// Members not yet materialised into real nodes.
    pub remaining: usize,
    /// A few member labels, shown in the super-node's label for context.
    pub sample: Vec<String>,
}

/// Split per-relation counts into the groups that collapse into super-nodes and
/// the groups expanded as individual nodes, honouring the requested direction.
///
/// A group collapses if its count exceeds `threshold`, OR if collapsing it is
/// needed to keep the total individual nodes within `budget` (largest groups
/// first, never collapsing groups smaller than `MIN_BUDGET_COLLAPSE`).
pub fn plan_groups(
    counts: &[RelationCounts],
    dir: Dir,
    threshold: usize,
    budget: usize,
) -> (Vec<GroupPlan>, Vec<GroupPlan>) {
    let mut collapse = Vec::new();
    let mut individual = Vec::new();
    let want_out = matches!(dir, Dir::Out | Dir::Both);
    let want_in = matches!(dir, Dir::In | Dir::Both);

    let consider = |relation: &str,
                    outgoing: bool,
                    count: usize,
                    collapse: &mut Vec<GroupPlan>,
                    individual: &mut Vec<GroupPlan>| {
        if count == 0 {
            return;
        }
        let plan = GroupPlan {
            relation: relation.to_string(),
            outgoing,
            count,
        };
        if count > threshold {
            collapse.push(plan);
        } else {
            individual.push(plan);
        }
    };

    for rc in counts {
        if want_out {
            consider(
                &rc.relation,
                true,
                rc.out as usize,
                &mut collapse,
                &mut individual,
            );
        }
        if want_in {
            consider(
                &rc.relation,
                false,
                rc.in_ as usize,
                &mut collapse,
                &mut individual,
            );
        }
    }

    // Budget pass: while the individual nodes overflow the budget, collapse the
    // largest remaining (non-trivial) individual group.
    loop {
        let total: usize = individual.iter().map(|g| g.count).sum();
        if total <= budget {
            break;
        }
        let Some((idx, _)) = individual
            .iter()
            .enumerate()
            .filter(|(_, g)| g.count >= MIN_BUDGET_COLLAPSE)
            .max_by_key(|(_, g)| g.count)
        else {
            break; // only singletons/pairs left — accept the overflow
        };
        collapse.push(individual.remove(idx));
    }

    (collapse, individual)
}

/// Format a list of sample member labels for a super-node label, abbreviating
/// each and capping the visible count.
pub fn format_sample(sample: &[String]) -> String {
    const PER: usize = 18;
    let shown: Vec<String> = sample
        .iter()
        .take(3)
        .map(|s| {
            if s.chars().count() > PER {
                let head: String = s.chars().take(PER - 1).collect();
                format!("{head}…")
            } else {
                s.clone()
            }
        })
        .collect();
    shown.join(", ")
}

/// Deterministic synthetic id for a parent's relation group, so re-expanding the
/// same parent+relation+direction maps to the same super-node.
pub fn super_id(parent: &str, relation: &str, outgoing: bool) -> NodeId {
    let d = if outgoing { "out" } else { "in" };
    NodeId(format!("{SUPER_TAG}\0{parent}\0{relation}\0{d}"))
}

/// Whether an id belongs to a super-node.
pub fn is_super_id(id: &NodeId) -> bool {
    id.0.starts_with(SUPER_TAG)
}

/// Display label for a super-node, e.g.
/// `▣ isAffiliatedTo ×340: Bayern, Ajax, …`. The sample names tell you what is
/// inside the group without expanding it.
pub fn super_label(relation: &str, remaining: usize, sample: &[String]) -> String {
    let short = relation.rsplit('/').next().unwrap_or(relation);
    if sample.is_empty() {
        format!("▣ {short} ×{remaining}")
    } else {
        let more = if sample.len() < remaining {
            ", …"
        } else {
            ""
        };
        format!("▣ {short} ×{remaining}: {}{more}", format_sample(sample))
    }
}

/// FNV-1a 64-bit hash, used to mint stable synthetic edge/triple ids that won't
/// collide with the small sequential ids assigned at import.
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Synthetic triple id for the synthetic edge parent→super.
pub fn super_edge_tid(id: &NodeId) -> u64 {
    fnv1a(id.0.as_bytes())
}

/// Deterministic synthetic triple id for an aggregated member edge, so the same
/// (source, relation, target) never produces a duplicate edge.
pub fn member_edge_tid(source: &str, relation: &str, target: &str) -> u64 {
    fnv1a(format!("{source}\0{relation}\0{target}").as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rc(rel: &str, out: u64, in_: u64) -> RelationCounts {
        RelationCounts {
            relation: rel.into(),
            out,
            in_,
        }
    }

    const BIG_BUDGET: usize = 10_000; // disable the budget pass for threshold tests

    #[test]
    fn plan_collapses_above_threshold_only() {
        let counts = vec![rc("big", 16, 0), rc("edge", 15, 0), rc("small", 3, 0)];
        let (collapse, individual) = plan_groups(&counts, Dir::Out, SUPER_THRESHOLD, BIG_BUDGET);
        assert_eq!(collapse.len(), 1);
        assert_eq!(collapse[0].relation, "big");
        // 15 is NOT > 15, so it stays individual along with "small".
        assert_eq!(individual.len(), 2);
        assert!(individual.iter().any(|g| g.relation == "edge"));
    }

    #[test]
    fn plan_honours_direction() {
        let counts = vec![rc("r", 20, 30)];
        let (out_only, _) = plan_groups(&counts, Dir::Out, SUPER_THRESHOLD, BIG_BUDGET);
        assert_eq!(out_only.len(), 1);
        assert!(out_only[0].outgoing);

        let (in_only, _) = plan_groups(&counts, Dir::In, SUPER_THRESHOLD, BIG_BUDGET);
        assert_eq!(in_only.len(), 1);
        assert!(!in_only[0].outgoing);

        let (both, _) = plan_groups(&counts, Dir::Both, SUPER_THRESHOLD, BIG_BUDGET);
        assert_eq!(both.len(), 2);
    }

    #[test]
    fn empty_counts_plan_empty() {
        let (c, i) = plan_groups(&[], Dir::Both, SUPER_THRESHOLD, BIG_BUDGET);
        assert!(c.is_empty() && i.is_empty());
    }

    #[test]
    fn budget_collapses_largest_medium_groups() {
        // Four groups of 12 (none over the 15 threshold) = 48 individual nodes.
        // With a budget of 25, the largest are collapsed until total <= 25.
        let counts = vec![
            rc("a", 12, 0),
            rc("b", 12, 0),
            rc("c", 12, 0),
            rc("d", 12, 0),
        ];
        let (collapse, individual) = plan_groups(&counts, Dir::Out, SUPER_THRESHOLD, 25);
        let total: usize = individual.iter().map(|g| g.count).sum();
        assert!(
            total <= 25,
            "individual total {total} should fit the budget"
        );
        assert!(
            !collapse.is_empty(),
            "some groups must collapse for the budget"
        );
    }

    #[test]
    fn budget_does_not_collapse_singletons() {
        // 40 distinct relations each with a single neighbour: collapsing into
        // "×1" boxes would be worse, so they stay individual despite the budget.
        let counts: Vec<RelationCounts> = (0..40).map(|i| rc(&format!("r{i}"), 1, 0)).collect();
        let (collapse, individual) = plan_groups(&counts, Dir::Out, SUPER_THRESHOLD, 25);
        assert!(collapse.is_empty());
        assert_eq!(individual.len(), 40);
    }

    #[test]
    fn super_id_is_deterministic_and_distinct() {
        let a = super_id("Einstein", "isAffiliatedTo", true);
        let b = super_id("Einstein", "isAffiliatedTo", true);
        assert_eq!(a, b);
        assert!(is_super_id(&a));
        // Direction and relation change the id.
        assert_ne!(a, super_id("Einstein", "isAffiliatedTo", false));
        assert_ne!(a, super_id("Einstein", "influences", true));
        // A real id is never mistaken for a super.
        assert!(!is_super_id(&NodeId("Einstein".into())));
    }

    #[test]
    fn super_label_uses_short_relation_and_samples() {
        assert_eq!(super_label("/r/IsA", 340, &[]), "▣ IsA ×340");
        let sample = vec!["Bayern".to_string(), "Ajax".to_string()];
        let label = super_label("/r/isAffiliatedTo", 340, &sample);
        assert!(label.starts_with("▣ isAffiliatedTo ×340: Bayern, Ajax"));
        assert!(label.ends_with(", …"), "more members remain: {label}");
        // When the sample covers everything, no trailing ellipsis.
        assert_eq!(super_label("r", 2, &sample), "▣ r ×2: Bayern, Ajax");
    }

    #[test]
    fn member_edge_tid_is_stable_and_order_sensitive() {
        let a = member_edge_tid("x", "r", "y");
        assert_eq!(a, member_edge_tid("x", "r", "y"));
        assert_ne!(a, member_edge_tid("y", "r", "x"));
    }
}
