//! Turtle-lite ingest. Turtle is the human-friendly RDF serialization layered on
//! top of N-Triples: it adds `@prefix` declarations, prefixed names (`ex:Thing`),
//! the `a` keyword for `rdf:type`, and predicate/object lists (`;` and `,`).
//!
//! This parser covers that common subset — enough for the vast majority of
//! published `.ttl` dumps. It deliberately does NOT implement nested blank-node
//! property lists (`[ ... ]`) or RDF collections (`( ... )`); a statement using
//! those is skipped and counted as failed rather than mis-parsed.

use crate::models::RawTriple;
use std::collections::HashMap;

const RDF_TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";

/// Parse a whole Turtle document into triples, returning `(triples, skipped)`
/// where `skipped` counts statements that used unsupported syntax.
pub fn parse(input: &str) -> (Vec<RawTriple>, usize) {
    let tokens = lex(input);
    Parser::new(tokens).run()
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    /// `<iri>` (without the angle brackets) or an already-expanded value.
    Iri(String),
    /// A prefixed name `prefix:local` (prefix may be empty).
    Prefixed(String, String),
    /// A literal's lexical value (quotes/datatype/lang stripped).
    Literal(String),
    /// Blank node label `_:b`.
    Blank(String),
    /// The `a` keyword (= rdf:type).
    A,
    Prefix,
    Base,
    Semicolon,
    Comma,
    Dot,
    /// Unsupported construct (`[`, `]`, `(`, `)`); makes its statement fail.
    Unsupported,
}

fn lex(input: &str) -> Vec<Tok> {
    let mut toks = Vec::new();
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        match c {
            b' ' | b'\t' | b'\r' | b'\n' => i += 1,
            b'#' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'<' => {
                let start = i + 1;
                while i < bytes.len() && bytes[i] != b'>' {
                    i += 1;
                }
                toks.push(Tok::Iri(input[start..i].to_string()));
                i += 1; // skip '>'
            }
            b'"' => {
                let (text, next) = lex_literal(input, i);
                toks.push(Tok::Literal(text));
                i = next;
            }
            b';' => {
                toks.push(Tok::Semicolon);
                i += 1;
            }
            b',' => {
                toks.push(Tok::Comma);
                i += 1;
            }
            b'.' => {
                // A '.' ends a statement (it is never the start of a token here).
                toks.push(Tok::Dot);
                i += 1;
            }
            b'[' | b']' | b'(' | b')' => {
                toks.push(Tok::Unsupported);
                i += 1;
            }
            b'@' => {
                let start = i;
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                    i += 1;
                }
                match &input[start..i] {
                    "@prefix" => toks.push(Tok::Prefix),
                    "@base" => toks.push(Tok::Base),
                    _ => toks.push(Tok::Unsupported),
                }
            }
            _ => {
                // Bareword: `a`, a prefixed name, or a blank node.
                let start = i;
                while i < bytes.len() && is_name_byte(bytes[i]) {
                    i += 1;
                }
                if i == start {
                    i += 1; // unknown char, skip
                    continue;
                }
                let word = &input[start..i];
                toks.push(classify_word(word));
            }
        }
    }
    toks
}

/// Read a `"..."` literal starting at `i`, returning its text and the index past
/// any datatype/language suffix.
fn lex_literal(input: &str, i: usize) -> (String, usize) {
    let bytes = input.as_bytes();
    let mut j = i + 1;
    while j < bytes.len() {
        if bytes[j] == b'"' && bytes[j - 1] != b'\\' {
            break;
        }
        j += 1;
    }
    let text = input[i + 1..j.min(bytes.len())].to_string();
    let mut k = (j + 1).min(bytes.len());
    // Skip a ^^<dt> / ^^pfx:name datatype or @lang suffix.
    while k < bytes.len()
        && !bytes[k].is_ascii_whitespace()
        && !matches!(bytes[k], b';' | b',' | b'.')
    {
        k += 1;
    }
    (text, k)
}

fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'-' | b'.' | b'/' | b'#' | b'%')
}

fn classify_word(word: &str) -> Tok {
    if word == "a" {
        return Tok::A;
    }
    if let Some(rest) = word.strip_prefix("_:") {
        return Tok::Blank(rest.to_string());
    }
    match word.split_once(':') {
        Some((p, local)) => Tok::Prefixed(p.to_string(), local.to_string()),
        None => Tok::Prefixed(String::new(), word.to_string()),
    }
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
    prefixes: HashMap<String, String>,
    out: Vec<RawTriple>,
    skipped: usize,
}

impl Parser {
    fn new(toks: Vec<Tok>) -> Self {
        Parser {
            toks,
            pos: 0,
            prefixes: HashMap::new(),
            out: Vec::new(),
            skipped: 0,
        }
    }

    fn run(mut self) -> (Vec<RawTriple>, usize) {
        while self.pos < self.toks.len() {
            match &self.toks[self.pos] {
                Tok::Prefix => self.directive_prefix(),
                Tok::Base => self.skip_to_dot(), // @base not applied; skip cleanly
                Tok::Dot => self.pos += 1,
                _ => self.statement(),
            }
        }
        (self.out, self.skipped)
    }

    fn directive_prefix(&mut self) {
        self.pos += 1; // @prefix
        let ns = match self.toks.get(self.pos) {
            Some(Tok::Prefixed(p, local)) if local.is_empty() => p.clone(),
            _ => {
                self.skip_to_dot();
                return;
            }
        };
        self.pos += 1;
        let iri = match self.toks.get(self.pos) {
            Some(Tok::Iri(i)) => i.clone(),
            _ => {
                self.skip_to_dot();
                return;
            }
        };
        self.pos += 1;
        self.prefixes.insert(ns, iri);
        self.skip_to_dot();
    }

    /// Parse `subject (verb objectList (',' object)*) (';' ...)* '.'`.
    fn statement(&mut self) {
        let Some(subject) = self.term() else {
            self.skip_to_dot();
            return;
        };
        loop {
            // verb
            let verb = match self.toks.get(self.pos) {
                Some(Tok::A) => {
                    self.pos += 1;
                    Some((RDF_TYPE.to_string(), Some("type".to_string())))
                }
                _ => self.term(),
            };
            let Some((relation, relation_label)) = verb else {
                self.skip_to_dot();
                return;
            };
            // object list
            loop {
                let Some(object) = self.term() else {
                    self.skip_to_dot();
                    return;
                };
                self.emit(&subject, &relation, &relation_label, &object);
                match self.toks.get(self.pos) {
                    Some(Tok::Comma) => self.pos += 1,
                    _ => break,
                }
            }
            match self.toks.get(self.pos) {
                Some(Tok::Semicolon) => {
                    self.pos += 1;
                    continue;
                }
                Some(Tok::Dot) => {
                    self.pos += 1;
                    break;
                }
                None => break,
                _ => {
                    self.skip_to_dot();
                    break;
                }
            }
        }
    }

    /// Read one RDF term (subject or object) and resolve it to `(value, label)`.
    /// Returns `None` (and counts a skip) on unsupported syntax.
    fn term(&mut self) -> Option<(String, Option<String>)> {
        let tok = self.toks.get(self.pos)?.clone();
        match tok {
            Tok::Iri(iri) => {
                self.pos += 1;
                let label = local_name(&iri);
                Some((iri, label))
            }
            Tok::Prefixed(p, local) => {
                self.pos += 1;
                let base = self.prefixes.get(&p)?.clone();
                let iri = format!("{base}{local}");
                Some((iri, Some(local)))
            }
            Tok::Blank(b) => {
                self.pos += 1;
                Some((format!("_:{b}"), None))
            }
            Tok::Literal(text) => {
                self.pos += 1;
                Some((text.clone(), Some(text)))
            }
            Tok::Unsupported => {
                self.skipped += 1;
                None
            }
            _ => None,
        }
    }

    fn emit(
        &mut self,
        subject: &(String, Option<String>),
        relation: &str,
        relation_label: &Option<String>,
        object: &(String, Option<String>),
    ) {
        if subject.0.is_empty() || relation.is_empty() || object.0.is_empty() {
            return;
        }
        self.out.push(RawTriple {
            source: subject.0.clone(),
            relation: relation.to_string(),
            target: object.0.clone(),
            source_label: subject.1.clone(),
            target_label: object.1.clone(),
            relation_label: relation_label.clone(),
            dedup_values: Vec::new(),
        });
    }

    fn skip_to_dot(&mut self) {
        while self.pos < self.toks.len() {
            let is_dot = matches!(self.toks[self.pos], Tok::Dot);
            self.pos += 1;
            if is_dot {
                break;
            }
        }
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

    #[test]
    fn expands_prefixes_and_predicate_object_lists() {
        let doc = r#"
            @prefix ex: <http://ex.org/> .
            ex:Einstein a ex:Person ;
                ex:bornIn ex:Ulm ;
                ex:field ex:Physics, ex:Relativity .
        "#;
        let (triples, skipped) = parse(doc);
        assert_eq!(skipped, 0);
        // a Person ; bornIn Ulm ; field Physics ; field Relativity = 4 triples.
        assert_eq!(triples.len(), 4);

        let einstein = "http://ex.org/Einstein";
        assert!(triples.iter().all(|t| t.source == einstein));
        // `a` expanded to rdf:type.
        assert!(
            triples
                .iter()
                .any(|t| t.relation.ends_with("#type") && t.target == "http://ex.org/Person")
        );
        // Object list produced two `field` triples.
        let fields: Vec<&str> = triples
            .iter()
            .filter(|t| t.relation == "http://ex.org/field")
            .map(|t| t.target.as_str())
            .collect();
        assert_eq!(fields.len(), 2);
        assert!(fields.contains(&"http://ex.org/Physics"));
        assert!(fields.contains(&"http://ex.org/Relativity"));
    }

    #[test]
    fn handles_full_iris_and_literals() {
        let doc = "<http://a/x> <http://a/name> \"Mr X\"@en .";
        let (triples, skipped) = parse(doc);
        assert_eq!(skipped, 0);
        assert_eq!(triples.len(), 1);
        assert_eq!(triples[0].source, "http://a/x");
        assert_eq!(triples[0].target, "Mr X");
        assert_eq!(triples[0].source_label.as_deref(), Some("x"));
    }

    #[test]
    fn skips_unsupported_blank_node_lists() {
        let doc = r#"
            @prefix ex: <http://ex.org/> .
            ex:a ex:knows [ ex:name "anon" ] .
            ex:a ex:likes ex:b .
        "#;
        let (triples, skipped) = parse(doc);
        // The blank-node-list statement is skipped; the plain one survives.
        assert!(skipped >= 1);
        assert!(triples.iter().any(|t| t.target == "http://ex.org/b"));
    }

    #[test]
    fn empty_document_is_empty() {
        let (triples, skipped) = parse("# just a comment\n");
        assert!(triples.is_empty());
        assert_eq!(skipped, 0);
    }
}
