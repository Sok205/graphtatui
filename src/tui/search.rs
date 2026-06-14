//! Fuzzy node finder for the explorer: matches a typed query against every
//! node's id+label so a node can be found without knowing its exact id. Uses the
//! same matcher (`nucleo`) that Helix and television use.

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

/// Max number of ranked results kept per query (the overlay shows a slice).
const RESULT_LIMIT: usize = 100;

struct Candidate {
    id: String,
    label: String,
    /// What the matcher scores against (label and id, deduplicated).
    haystack: String,
}

/// Holds the candidate node set plus the live query, ranked results, and
/// selection. Matching is pure and synchronous; nucleo's matcher is fast enough
/// to rescore ~100k short candidates per keystroke.
pub struct NodeFinder {
    matcher: Matcher,
    char_buf: Vec<char>,
    candidates: Vec<Candidate>,
    pub query: String,
    /// Every index matching the current query (untruncated), so appending a
    /// character can narrow this set instead of rescanning all candidates.
    matching: Vec<usize>,
    /// Top-ranked slice of `matching` for display, best match first.
    results: Vec<usize>,
    pub selected: usize,
}

impl NodeFinder {
    /// Build a finder over `(id, label)` pairs. With an empty query the results
    /// are simply the first candidates, so the list is never blank.
    pub fn new(nodes: Vec<(String, String)>) -> Self {
        let candidates = nodes
            .into_iter()
            .map(|(id, label)| {
                let haystack = if label.is_empty() || label == id {
                    id.clone()
                } else {
                    format!("{label} {id}")
                };
                Candidate {
                    id,
                    label,
                    haystack,
                }
            })
            .collect();
        let mut finder = NodeFinder {
            matcher: Matcher::new(Config::DEFAULT),
            char_buf: Vec::new(),
            candidates,
            query: String::new(),
            matching: Vec::new(),
            results: Vec::new(),
            selected: 0,
        };
        finder.rescore(true);
        finder
    }

    /// Number of candidate nodes loaded.
    pub fn candidate_count(&self) -> usize {
        self.candidates.len()
    }

    /// Number of current matches.
    pub fn result_count(&self) -> usize {
        self.results.len()
    }

    pub fn push_char(&mut self, c: char) {
        self.query.push(c);
        // Appending a char can only shrink the match set, so rescan survivors only.
        self.rescore(false);
    }

    pub fn pop_char(&mut self) {
        self.query.pop();
        // Removing a char can re-admit candidates, so rescan everything.
        self.rescore(true);
    }

    pub fn select_next(&mut self) {
        if !self.results.is_empty() {
            self.selected = (self.selected + 1) % self.results.len();
        }
    }

    pub fn select_prev(&mut self) {
        if !self.results.is_empty() {
            self.selected = (self.selected + self.results.len() - 1) % self.results.len();
        }
    }

    /// Id of the currently selected match, if any.
    pub fn selected_id(&self) -> Option<&str> {
        self.results
            .get(self.selected)
            .map(|&i| self.candidates[i].id.as_str())
    }

    /// A window of at most `max` matches as `(label, id, is_selected)`, scrolled
    /// so the selected match is always within the window. Lets the overlay page
    /// through all results with ↑/↓ rather than only ever showing the top `max`.
    pub fn visible(&self, max: usize) -> Vec<(&str, &str, bool)> {
        if self.results.is_empty() || max == 0 {
            return Vec::new();
        }
        // Keep the selected row in view: once it scrolls past the last visible
        // slot, advance the window so the selection sits at the bottom.
        let start = if self.selected < max {
            0
        } else {
            self.selected - max + 1
        };
        self.results
            .iter()
            .enumerate()
            .skip(start)
            .take(max)
            .map(|(rank, &i)| {
                let c = &self.candidates[i];
                let label = if c.label.is_empty() {
                    c.id.as_str()
                } else {
                    c.label.as_str()
                };
                (label, c.id.as_str(), rank == self.selected)
            })
            .collect()
    }

    /// Recompute `matching` (and the display `results`). When `full`, scores
    /// every candidate; otherwise only the current `matching` set (valid when the
    /// query just gained a character — fuzzy matches can only shrink).
    fn rescore(&mut self, full: bool) {
        self.selected = 0;
        if self.query.is_empty() {
            self.matching = (0..self.candidates.len()).collect();
            self.results = self.matching.iter().take(RESULT_LIMIT).copied().collect();
            return;
        }

        let pattern = Pattern::parse(&self.query, CaseMatching::Ignore, Normalization::Smart);
        let scope: Vec<usize> = if full {
            (0..self.candidates.len()).collect()
        } else {
            std::mem::take(&mut self.matching)
        };

        let mut scored: Vec<(usize, u32)> = Vec::with_capacity(scope.len().min(4096));
        for i in scope {
            let haystack = Utf32Str::new(&self.candidates[i].haystack, &mut self.char_buf);
            if let Some(score) = pattern.score(haystack, &mut self.matcher) {
                scored.push((i, score));
            }
        }
        self.matching = scored.iter().map(|(i, _)| *i).collect();

        // Pull the top RESULT_LIMIT to the front in O(n) before sorting just those,
        // so a query matching 100k+ candidates never pays an O(n log n) full sort.
        let candidates = &self.candidates;
        let rank = |a: &(usize, u32), b: &(usize, u32)| {
            b.1.cmp(&a.1)
                .then_with(|| candidates[a.0].id.cmp(&candidates[b.0].id))
        };
        if scored.len() > RESULT_LIMIT {
            scored.select_nth_unstable_by(RESULT_LIMIT - 1, rank);
            scored.truncate(RESULT_LIMIT);
        }
        scored.sort_by(rank);
        self.results = scored.into_iter().map(|(i, _)| i).collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finder() -> NodeFinder {
        NodeFinder::new(vec![
            ("Albert_Einstein".into(), "Albert_Einstein".into()),
            ("Albrecht_Durer".into(), "Albrecht_Durer".into()),
            ("France".into(), "France".into()),
            ("Erwin_Schrodinger".into(), "Erwin_Schrodinger".into()),
        ])
    }

    #[test]
    fn empty_query_lists_all_candidates() {
        let f = finder();
        assert_eq!(f.result_count(), 4);
        assert_eq!(f.candidate_count(), 4);
    }

    #[test]
    fn fuzzy_query_ranks_best_match_first() {
        let mut f = finder();
        for c in "einstein".chars() {
            f.push_char(c);
        }
        assert_eq!(f.selected_id(), Some("Albert_Einstein"));
    }

    #[test]
    fn subsequence_match_works() {
        let mut f = finder();
        for c in "schrod".chars() {
            f.push_char(c);
        }
        assert_eq!(f.selected_id(), Some("Erwin_Schrodinger"));
    }

    #[test]
    fn no_match_yields_empty_results() {
        let mut f = finder();
        for c in "zzzzzz".chars() {
            f.push_char(c);
        }
        assert_eq!(f.result_count(), 0);
        assert_eq!(f.selected_id(), None);
    }

    #[test]
    fn backspace_restores_matches() {
        let mut f = finder();
        for c in "zfrance".chars() {
            f.push_char(c);
        }
        assert_eq!(f.result_count(), 0); // leading 'z' breaks it
        f.pop_char_n("zfrance".len()); // clear back to empty via repeated pops
        assert_eq!(f.result_count(), 4);
    }

    #[test]
    fn visible_window_follows_selection_past_the_first_page() {
        // 20 candidates, empty query -> all match in id order.
        let nodes: Vec<(String, String)> = (0..20)
            .map(|i| (format!("node{i:02}"), String::new()))
            .collect();
        let mut f = NodeFinder::new(nodes);
        // Move selection to rank 12, with a window of 5 rows.
        for _ in 0..12 {
            f.select_next();
        }
        let win = f.visible(5);
        assert_eq!(win.len(), 5);
        // The selected row (rank 12) must be present and flagged.
        assert!(win.iter().any(|(_, _, sel)| *sel));
        // Window should end at the selection: last row is the selected one.
        assert!(win.last().unwrap().2, "selected should be the bottom row");
        assert_eq!(win.last().unwrap().1, "node12");
    }

    #[test]
    fn select_wraps_around() {
        let f0 = finder();
        let mut f = f0;
        f.select_prev(); // from 0 wraps to last
        assert_eq!(f.selected, f.result_count() - 1);
        f.select_next(); // wraps back to 0
        assert_eq!(f.selected, 0);
    }

    impl NodeFinder {
        fn pop_char_n(&mut self, n: usize) {
            for _ in 0..n {
                self.pop_char();
            }
        }
    }

    #[test]
    #[ignore = "requires the imported YAGO3-10 store; run: cargo test yago_search -- --ignored --nocapture"]
    fn yago_search_finds_einstein_fast() {
        use crate::db::{GraphRepository, connect_read_optimized};
        let db = connect_read_optimized("./data/yago3-10-rocksdb").unwrap();
        let repo = GraphRepository::new(db);

        let t0 = std::time::Instant::now();
        let nodes = crate::queries::load_all_nodes(&repo).unwrap();
        let n = nodes.len();
        let mut f = NodeFinder::new(nodes);
        eprintln!("loaded {n} nodes in {:?}", t0.elapsed());

        let t1 = std::time::Instant::now();
        for c in "einstein".chars() {
            f.push_char(c);
        }
        let total = t1.elapsed();
        eprintln!(
            "8 keystrokes over {n} candidates in {total:?} (~{:?}/key), {} matches, top={:?}",
            total / 8,
            f.result_count(),
            f.selected_id()
        );
        // Albert_Einstein should be among the visible matches for "einstein".
        let ids: Vec<&str> = f.visible(100).iter().map(|(_, id, _)| *id).collect();
        assert!(
            ids.contains(&"Albert_Einstein"),
            "Albert_Einstein not in top matches: {ids:?}"
        );
    }
}
