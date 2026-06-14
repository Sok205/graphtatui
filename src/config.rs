//! Dataset configuration: the per-dataset TOML descriptor that maps an arbitrary
//! tabular file onto the (source, relation, target) triple model.

use serde::Deserialize;
use std::collections::HashMap;
use std::path::Path;

/// How a triple role maps onto a column: either a header name or a 0-based index.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum ColumnSpec {
    Index(usize),
    Name(String),
}

#[derive(Debug, Clone, Deserialize)]
pub struct Columns {
    pub source: ColumnSpec,
    pub relation: ColumnSpec,
    pub target: ColumnSpec,
    pub source_label: Option<ColumnSpec>,
    pub target_label: Option<ColumnSpec>,
    pub relation_label: Option<ColumnSpec>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Input {
    pub path: String,
    #[serde(default = "default_delimiter")]
    pub delimiter: String,
    #[serde(default = "default_true")]
    pub has_header: bool,
    /// Input file format: "csv"/"tsv" (delimited, column-mapped) or
    /// "ntriples"/"nt" (line-based RDF). Defaults to delimited.
    #[serde(default)]
    pub format: Option<String>,
}

/// How the input file is parsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputFormat {
    /// Delimited (CSV/TSV), mapped through `[columns]`.
    Delimited,
    /// Line-based N-Triples RDF (`<s> <p> <o> .`); `[columns]` is ignored.
    NTriples,
    /// Turtle RDF (`@prefix`, prefixed names, `a`, `;`/`,` lists).
    Turtle,
}

impl Input {
    /// Resolve the configured format, erroring on an unknown name.
    pub fn format(&self) -> Result<InputFormat, String> {
        match self
            .format
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
        {
            None => Ok(InputFormat::Delimited),
            Some(f) => match f.as_str() {
                "csv" | "tsv" | "delimited" => Ok(InputFormat::Delimited),
                "ntriples" | "nt" | "n-triples" => Ok(InputFormat::NTriples),
                "turtle" | "ttl" => Ok(InputFormat::Turtle),
                _ => Err(format!(
                    "unknown input format '{f}' (use 'csv', 'ntriples', or 'turtle')"
                )),
            },
        }
    }
}

fn default_delimiter() -> String {
    "\t".to_string()
}
fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct IdConfig {
    /// Extra columns folded into the triple-id hash (in declared order).
    #[serde(default)]
    pub dedup_columns: Vec<ColumnSpec>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct VizConfig {
    /// Optional explicit relation -> color-name overrides for the explorer.
    #[serde(default)]
    pub relation_colors: HashMap<String, String>,
    /// Optional default chrome theme: "synthwave", "matrix", or "mono".
    #[serde(default)]
    pub theme: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DatasetConfig {
    pub name: String,
    pub db_path: String,
    pub input: Input,
    pub columns: Columns,
    #[serde(default)]
    pub id: IdConfig,
    #[serde(default)]
    pub viz: VizConfig,
}

impl DatasetConfig {
    /// The CSV delimiter as a single byte, erroring if the config gives more.
    pub fn delimiter_byte(&self) -> Result<u8, String> {
        let b = self.input.delimiter.as_bytes();
        if b.len() != 1 {
            return Err(format!(
                "delimiter must be a single byte, got {:?}",
                self.input.delimiter
            ));
        }
        Ok(b[0])
    }

    /// Load and validate a config from a TOML file.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("reading config {}: {e}", path.display()))?;
        let cfg: DatasetConfig =
            toml::from_str(&text).map_err(|e| format!("parsing config {}: {e}", path.display()))?;
        cfg.input.format()?; // reject an unknown input format early
        if cfg.input.format()? == InputFormat::Delimited {
            cfg.delimiter_byte()?;
        }
        Ok(cfg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
name = "demo"
db_path = "./data/demo-rocksdb"

[input]
path = "./data/demo.tsv"
delimiter = "\t"
has_header = true

[columns]
source = "node1"
relation = "relation"
target = "node2"
source_label = "node1;label"

[id]
dedup_columns = ["source"]

[viz.relation_colors]
"/r/Synonym" = "green"
"#;

    #[test]
    fn parses_full_config() {
        let cfg: DatasetConfig = toml::from_str(SAMPLE).unwrap();
        assert_eq!(cfg.name, "demo");
        assert_eq!(cfg.columns.source, ColumnSpec::Name("node1".into()));
        assert_eq!(cfg.columns.target_label, None);
        assert_eq!(
            cfg.id.dedup_columns,
            vec![ColumnSpec::Name("source".into())]
        );
        assert_eq!(cfg.viz.relation_colors.get("/r/Synonym").unwrap(), "green");
    }

    #[test]
    fn column_spec_accepts_index_and_defaults_apply() {
        let cfg: DatasetConfig = toml::from_str(
            "name='x'\ndb_path='d'\n[input]\npath='p'\n[columns]\nsource=0\nrelation=1\ntarget=2\n",
        )
        .unwrap();
        assert_eq!(cfg.columns.source, ColumnSpec::Index(0));
        assert!(cfg.input.has_header);
        assert_eq!(cfg.input.delimiter, "\t");
        assert!(cfg.id.dedup_columns.is_empty());
    }

    #[test]
    fn input_format_defaults_to_delimited_and_parses_ntriples() {
        let cfg: DatasetConfig = toml::from_str(SAMPLE).unwrap();
        assert_eq!(cfg.input.format(), Ok(InputFormat::Delimited));

        let nt: DatasetConfig = toml::from_str(
            "name='x'\ndb_path='d'\n[input]\npath='p'\nformat='ntriples'\n[columns]\nsource=0\nrelation=1\ntarget=2\n",
        )
        .unwrap();
        assert_eq!(nt.input.format(), Ok(InputFormat::NTriples));

        let bad: DatasetConfig = toml::from_str(
            "name='x'\ndb_path='d'\n[input]\npath='p'\nformat='parquet'\n[columns]\nsource=0\nrelation=1\ntarget=2\n",
        )
        .unwrap();
        assert!(bad.input.format().is_err());
    }

    #[test]
    fn multi_byte_delimiter_rejected() {
        let cfg: DatasetConfig = toml::from_str(
            "name='x'\ndb_path='d'\n[input]\npath='p'\ndelimiter='::'\n[columns]\nsource=0\nrelation=1\ntarget=2\n",
        )
        .unwrap();
        assert!(cfg.delimiter_byte().is_err());
    }
}
