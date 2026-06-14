//! Command palette parser for the explorer. A small, line-based query language
//! typed after `:` — the in-TUI replacement for the old Queries screen. Results
//! render into the graph (nodes added + highlighted) rather than as a text list.
//!
//! Grammar (case-insensitive verbs):
//!
//! ```text
//!   seed <node>
//!   path <a> <b>
//!   neighbors [<node>] [via <rel>[>|<](,<rel>[>|<])*] [depth <n>]
//!   expand    [<node>] [via ...] [depth <n>]      # alias of neighbors
//!   traverse <node> <rel> <n>
//!   help
//! ```
//!
//! A relation suffix picks direction: `>` outgoing, `<` incoming, none = both.

/// Direction a relation filter matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Out,
    In,
    Both,
}

/// One relation + direction filter from a `via` clause.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelFilter {
    pub relation: String,
    pub dir: Dir,
}

/// A parsed palette command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Seed(String),
    Path(String, String),
    /// Expand `node` (or the current selection when `None`) following the given
    /// relation filters (empty = all relations) to `depth` hops.
    Neighbors {
        node: Option<String>,
        filters: Vec<RelFilter>,
        depth: u32,
    },
    Traverse {
        node: String,
        relation: String,
        depth: u32,
    },
    Help,
}

/// Parse a palette line (without the leading `:`). Returns a human-readable
/// error suitable for the status bar.
pub fn parse(input: &str) -> Result<Command, String> {
    let tokens: Vec<&str> = input.split_whitespace().collect();
    let (verb, rest) = tokens
        .split_first()
        .ok_or("type a command, e.g. `path A B`")?;

    // Split the remaining tokens into positionals and the via/depth modifiers.
    let mut positional: Vec<String> = Vec::new();
    let mut filters: Vec<RelFilter> = Vec::new();
    let mut depth: Option<u32> = None;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].to_ascii_lowercase().as_str() {
            "via" => {
                let list = rest.get(i + 1).ok_or("`via` needs a relation list")?;
                filters = parse_rel_list(list)?;
                i += 2;
            }
            "depth" => {
                let n = rest.get(i + 1).ok_or("`depth` needs a number")?;
                depth = Some(n.parse().map_err(|_| format!("bad depth `{n}`"))?);
                i += 1 + 1;
            }
            _ => {
                positional.push(rest[i].to_string());
                i += 1;
            }
        }
    }

    match verb.to_ascii_lowercase().as_str() {
        "help" | "?" => Ok(Command::Help),
        "seed" | "s" => {
            let node = positional
                .into_iter()
                .next()
                .ok_or("seed needs a node id")?;
            Ok(Command::Seed(node))
        }
        "path" | "p" => {
            if positional.len() < 2 {
                return Err("path needs two node ids: `path A B`".into());
            }
            Ok(Command::Path(positional[0].clone(), positional[1].clone()))
        }
        "neighbors" | "neighbours" | "n" | "expand" | "e" => Ok(Command::Neighbors {
            node: positional.into_iter().next(),
            filters,
            depth: depth.unwrap_or(1),
        }),
        "traverse" | "t" => {
            if positional.len() < 2 {
                return Err("traverse needs `traverse <node> <relation> [n]`".into());
            }
            let node = positional[0].clone();
            let relation = positional[1].clone();
            // Depth may be a third positional or the `depth` modifier.
            let d = positional
                .get(2)
                .and_then(|s| s.parse().ok())
                .or(depth)
                .unwrap_or(1);
            Ok(Command::Traverse {
                node,
                relation,
                depth: d,
            })
        }
        other => Err(format!(
            "unknown command `{other}` — try seed/path/neighbors/traverse/help"
        )),
    }
}

/// Parse `rel>,rel2<,rel3` into relation filters.
fn parse_rel_list(list: &str) -> Result<Vec<RelFilter>, String> {
    let mut out = Vec::new();
    for raw in list.split(',') {
        let raw = raw.trim();
        if raw.is_empty() {
            continue;
        }
        let (relation, dir) = match raw.strip_suffix('>') {
            Some(r) => (r, Dir::Out),
            None => match raw.strip_suffix('<') {
                Some(r) => (r, Dir::In),
                None => (raw, Dir::Both),
            },
        };
        if relation.is_empty() {
            return Err(format!("empty relation in `{list}`"));
        }
        out.push(RelFilter {
            relation: relation.to_string(),
            dir,
        });
    }
    if out.is_empty() {
        return Err(format!("no relations in `{list}`"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_seed_and_path() {
        assert_eq!(
            parse("seed /c/en/cat").unwrap(),
            Command::Seed("/c/en/cat".into())
        );
        assert_eq!(
            parse("path A B").unwrap(),
            Command::Path("A".into(), "B".into())
        );
        assert!(parse("path A").is_err());
    }

    #[test]
    fn parses_neighbors_with_filters_and_depth() {
        let c = parse("neighbors X via influences>,bornIn< depth 2").unwrap();
        assert_eq!(
            c,
            Command::Neighbors {
                node: Some("X".into()),
                filters: vec![
                    RelFilter {
                        relation: "influences".into(),
                        dir: Dir::Out
                    },
                    RelFilter {
                        relation: "bornIn".into(),
                        dir: Dir::In
                    },
                ],
                depth: 2,
            }
        );
    }

    #[test]
    fn expand_without_node_uses_selection() {
        let c = parse("expand via isA").unwrap();
        assert_eq!(
            c,
            Command::Neighbors {
                node: None,
                filters: vec![RelFilter {
                    relation: "isA".into(),
                    dir: Dir::Both
                }],
                depth: 1,
            }
        );
    }

    #[test]
    fn traverse_takes_positional_or_modifier_depth() {
        assert_eq!(
            parse("traverse X rel 3").unwrap(),
            Command::Traverse {
                node: "X".into(),
                relation: "rel".into(),
                depth: 3
            }
        );
        assert_eq!(
            parse("traverse X rel depth 4").unwrap(),
            Command::Traverse {
                node: "X".into(),
                relation: "rel".into(),
                depth: 4
            }
        );
    }

    #[test]
    fn rejects_unknown_and_empty() {
        assert!(parse("frobnicate X").is_err());
        assert!(parse("").is_err());
        assert!(parse("neighbors X via").is_err());
    }
}
