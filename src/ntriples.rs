//! Minimal N-Triples ingest. N-Triples is the line-based RDF format
//! (`<subject> <predicate> <object> .`), the common interchange for knowledge
//! graphs (DBpedia, Wikidata, YAGO dumps). Each content line is one triple, so —
//! unlike a columnar CSV — it has no header to map; this module turns a line
//! straight into a [`RawTriple`].
//!
//! This is a pragmatic parser, not a full RDF 1.1 implementation: it handles
//! IRIs (`<...>`), blank nodes (`_:b`), and plain/typed/language literals
//! (`"..."`, `"..."^^<dt>`, `"..."@en`), deriving a human label from each IRI's
//! local name. Exotic escaping inside literals is passed through as-is.

use crate::models::RawTriple;

/// Result of parsing one line.
#[derive(Debug, PartialEq, Eq)]
pub enum Parsed {
    /// A well-formed triple.
    Triple(Box<RawTriple>),
    /// A blank line or comment — not an error, just nothing to import.
    Skip,
    /// A non-empty line that did not parse as a triple.
    Bad,
}

/// Parse a single N-Triples line.
pub fn parse_line(line: &str) -> Parsed {
    let s = line.trim();
    if s.is_empty() || s.starts_with('#') {
        return Parsed::Skip;
    }
    // Tolerate a missing trailing '.'.
    let s = s.strip_suffix('.').map(str::trim).unwrap_or(s);

    let Some((subj, rest)) = take_term(s) else {
        return Parsed::Bad;
    };
    let Some((pred, rest)) = take_term(rest) else {
        return Parsed::Bad;
    };
    let obj = rest.trim();
    if obj.is_empty() {
        return Parsed::Bad;
    }
    // N-Triples grammar: subject is an IRI or blank node, predicate is an IRI,
    // object is an IRI, blank node, or literal. This rejects free text.
    if !is_subject(subj) || !is_iri(pred) || !is_object(obj) {
        return Parsed::Bad;
    }

    let (source, source_label) = term_value(subj);
    let (relation, relation_label) = term_value(pred);
    let (target, target_label) = term_value(obj);
    if source.is_empty() || relation.is_empty() || target.is_empty() {
        return Parsed::Bad;
    }

    Parsed::Triple(Box::new(RawTriple {
        source,
        relation,
        target,
        source_label,
        target_label,
        relation_label,
        dedup_values: Vec::new(),
    }))
}

/// An IRI term: `<...>`.
fn is_iri(term: &str) -> bool {
    term.starts_with('<') && term.ends_with('>') && term.len() >= 2
}

/// A valid subject: IRI or blank node.
fn is_subject(term: &str) -> bool {
    is_iri(term) || term.starts_with("_:")
}

/// A valid object: IRI, blank node, or literal.
fn is_object(term: &str) -> bool {
    is_subject(term) || term.starts_with('"')
}

/// Split the leading RDF term off `s`, returning `(term, rest)`. Handles IRIs
/// (`<...>`), literals (`"..."` with optional `^^<dt>` / `@lang`), and blank
/// nodes / bare tokens (whitespace-delimited).
fn take_term(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start();
    if s.is_empty() {
        return None;
    }
    let bytes = s.as_bytes();
    match bytes[0] {
        b'<' => {
            let end = s.find('>')?;
            Some((&s[..=end], &s[end + 1..]))
        }
        b'"' => {
            // Closing quote is the next unescaped '"'.
            let mut i = 1;
            while i < bytes.len() {
                if bytes[i] == b'"' && bytes[i - 1] != b'\\' {
                    break;
                }
                i += 1;
            }
            if i >= bytes.len() {
                return None; // unterminated literal
            }
            // Include any ^^<...> or @lang suffix up to the next whitespace.
            let mut end = i + 1;
            while end < bytes.len() && !bytes[end].is_ascii_whitespace() {
                end += 1;
            }
            Some((&s[..end], &s[end..]))
        }
        _ => {
            let end = s.find(char::is_whitespace).unwrap_or(s.len());
            Some((&s[..end], &s[end..]))
        }
    }
}

/// Extract the stored value and an optional human label from one term.
fn term_value(term: &str) -> (String, Option<String>) {
    if let Some(iri) = term.strip_prefix('<').and_then(|t| t.strip_suffix('>')) {
        let label = local_name(iri);
        (iri.to_string(), label)
    } else if let Some(inner) = term.strip_prefix('"') {
        // Plain text of a literal: between the first and last quote.
        let text = inner.rfind('"').map_or(inner, |end| &inner[..end]);
        (text.to_string(), Some(text.to_string()))
    } else {
        // Blank node or bare token.
        (term.to_string(), None)
    }
}

/// The readable local name of an IRI: the part after the last `/`, `#`, or `:`.
fn local_name(iri: &str) -> Option<String> {
    let cut = iri
        .rfind(['/', '#'])
        .map(|i| i + 1)
        .or_else(|| iri.rfind(':').map(|i| i + 1))
        .unwrap_or(0);
    let name = &iri[cut..];
    (!name.is_empty() && name != iri).then(|| name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn triple(line: &str) -> RawTriple {
        match parse_line(line) {
            Parsed::Triple(t) => *t,
            other => panic!("expected a triple, got {other:?}"),
        }
    }

    #[test]
    fn parses_iri_triple_with_local_name_labels() {
        let t = triple("<http://ex.org/Einstein> <http://ex.org/bornIn> <http://ex.org/Ulm> .");
        assert_eq!(t.source, "http://ex.org/Einstein");
        assert_eq!(t.relation, "http://ex.org/bornIn");
        assert_eq!(t.target, "http://ex.org/Ulm");
        assert_eq!(t.source_label.as_deref(), Some("Einstein"));
        assert_eq!(t.relation_label.as_deref(), Some("bornIn"));
        assert_eq!(t.target_label.as_deref(), Some("Ulm"));
    }

    #[test]
    fn parses_literal_object_with_spaces() {
        let t = triple("<http://ex.org/Einstein> <http://ex.org/name> \"Albert Einstein\"@en .");
        assert_eq!(t.target, "Albert Einstein");
        assert_eq!(t.target_label.as_deref(), Some("Albert Einstein"));
    }

    #[test]
    fn parses_hash_iri_and_typed_literal() {
        let t = triple(
            "<http://ex.org/s#a> <http://ex.org/p#rel> \"42\"^^<http://www.w3.org/2001/XMLSchema#int> .",
        );
        assert_eq!(t.source_label.as_deref(), Some("a"));
        assert_eq!(t.relation_label.as_deref(), Some("rel"));
        assert_eq!(t.target, "42");
    }

    #[test]
    fn skips_blank_and_comment_lines() {
        assert_eq!(parse_line(""), Parsed::Skip);
        assert_eq!(parse_line("   "), Parsed::Skip);
        assert_eq!(parse_line("# a comment"), Parsed::Skip);
    }

    #[test]
    fn rejects_malformed_lines() {
        assert_eq!(parse_line("<only-subject> ."), Parsed::Bad);
        assert_eq!(parse_line("garbage without terms? no"), Parsed::Bad);
    }

    #[test]
    fn tolerates_missing_trailing_dot() {
        let t = triple("<a> <b> <c>");
        assert_eq!(
            (t.source.as_str(), t.relation.as_str(), t.target.as_str()),
            ("a", "b", "c")
        );
    }
}
