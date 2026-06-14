//! `peek`: sniff a data file and suggest a `dataset.toml`, so a new user does not
//! have to hand-author the column mapping. Detects RDF (N-Triples / Turtle) vs a
//! delimited table, the delimiter, a likely header, and the three triple roles.

use std::path::Path;

/// Read a sample of `path` and return a suggested config plus a one-line note on
/// what was detected.
pub fn suggest(path: &Path) -> Result<String, String> {
    let content = read_sample(path).map_err(|e| format!("reading {}: {e}", path.display()))?;
    let lines: Vec<&str> = content
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty())
        .take(50)
        .collect();
    if lines.is_empty() {
        return Err("file is empty".into());
    }

    let db_path = "./data/store-rocksdb";
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("dataset");

    let body = if lines.iter().any(|l| l.trim_start().starts_with("@prefix")) {
        rdf_config(
            name,
            db_path,
            path,
            "turtle",
            "Turtle RDF (@prefix detected)",
        )
    } else if looks_ntriples(&lines) {
        rdf_config(name, db_path, path, "ntriples", "N-Triples RDF")
    } else {
        delimited_config(name, db_path, path, &lines)
    };
    Ok(body)
}

fn read_sample(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut buf = vec![0u8; 64 * 1024];
    let n = f.read(&mut buf)?;
    buf.truncate(n);
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// Most sampled non-comment lines look like `<s> <p> <o> .`.
fn looks_ntriples(lines: &[&str]) -> bool {
    let data: Vec<&&str> = lines
        .iter()
        .filter(|l| !l.trim_start().starts_with('#'))
        .take(5)
        .collect();
    !data.is_empty()
        && data.iter().all(|l| {
            let t = l.trim();
            (t.starts_with('<') || t.starts_with("_:")) && t.ends_with('.')
        })
}

fn rdf_config(name: &str, db_path: &str, path: &Path, format: &str, note: &str) -> String {
    format!(
        "# detected: {note}\n\
         name = \"{name}\"\n\
         db_path = \"{db_path}\"\n\n\
         [input]\n\
         path = \"{}\"\n\
         format = \"{format}\"\n\n\
         # [columns] is ignored for RDF formats but required by the schema.\n\
         [columns]\n\
         source = 0\n\
         relation = 1\n\
         target = 2\n",
        path.display()
    )
}

fn delimited_config(name: &str, db_path: &str, path: &Path, lines: &[&str]) -> String {
    let first = lines[0];
    let (delim_char, delim_toml) = if first.contains('\t') {
        ('\t', "\\t")
    } else if first.contains(',') {
        (',', ",")
    } else if first.contains(';') {
        (';', ";")
    } else {
        ('\t', "\\t")
    };
    let cols: Vec<&str> = first.split(delim_char).collect();
    let ncol = cols.len();
    let has_header = looks_like_header(&cols);

    // Map the three roles. With a header, reference columns by name; otherwise by
    // 0-based index. A 3+ column file is assumed source/relation/target.
    let (source, relation, target) = if has_header && ncol >= 3 {
        (
            format!("\"{}\"", cols[0]),
            format!("\"{}\"", cols[1]),
            format!("\"{}\"", cols[2]),
        )
    } else {
        ("0".into(), "1".into(), "2".into())
    };

    format!(
        "# detected: delimited, {ncol} columns, delimiter {:?}, header: {has_header}\n\
         name = \"{name}\"\n\
         db_path = \"{db_path}\"\n\n\
         [input]\n\
         path = \"{}\"\n\
         delimiter = \"{delim_toml}\"\n\
         has_header = {has_header}\n\n\
         [columns]\n\
         source = {source}\n\
         relation = {relation}\n\
         target = {target}\n",
        delim_char,
        path.display()
    )
}

/// A row is probably a header when no field looks like a data value (an id with
/// `/`, `:`, or digits) and every field is a short word.
fn looks_like_header(cols: &[&str]) -> bool {
    !cols.is_empty()
        && cols.iter().all(|c| {
            let c = c.trim();
            !c.is_empty()
                && c.len() <= 32
                && !c.contains('/')
                && !c.chars().next().is_some_and(|ch| ch.is_ascii_digit())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_header_row() {
        assert!(looks_like_header(&["node1", "relation", "node2"]));
        // Data rows have id-ish values.
        assert!(!looks_like_header(&["/c/en/cat", "/r/IsA", "/c/en/animal"]));
    }

    #[test]
    fn recognizes_ntriples_sample() {
        let lines = vec!["<http://a/x> <http://a/p> <http://a/y> ."];
        assert!(looks_ntriples(&lines));
        let table = vec!["node1\trelation\tnode2"];
        assert!(!looks_ntriples(&table));
    }
}
