//! Generic ingest: resolves an arbitrary tabular row into a [`RawTriple`] using
//! the column mapping from the dataset config. All dataset-format specificity
//! lives here; nothing downstream knows the row shape.

use crate::config::{ColumnSpec, Columns, DatasetConfig, IdConfig};
use crate::models::RawTriple;
use csv::StringRecord;
use std::collections::HashMap;

/// Resolves [`ColumnSpec`]s to positions and pulls fields out of each record.
pub struct Resolver {
    columns: Columns,
    id: IdConfig,
    header: Option<HashMap<String, usize>>,
}

impl Resolver {
    /// Build a resolver, validating that the required roles resolve against the
    /// header (or are plain indices when the dataset has no header).
    pub fn new(cfg: &DatasetConfig, header: Option<&StringRecord>) -> Result<Self, String> {
        let header = header.map(|h| {
            h.iter()
                .enumerate()
                .map(|(i, name)| (name.to_string(), i))
                .collect()
        });
        let r = Resolver {
            columns: cfg.columns.clone(),
            id: cfg.id.clone(),
            header,
        };
        r.pos(&r.columns.source)?;
        r.pos(&r.columns.relation)?;
        r.pos(&r.columns.target)?;
        Ok(r)
    }

    fn pos(&self, spec: &ColumnSpec) -> Result<usize, String> {
        match spec {
            ColumnSpec::Index(i) => Ok(*i),
            ColumnSpec::Name(n) => self
                .header
                .as_ref()
                .ok_or_else(|| {
                    format!("column '{n}' referenced by name but dataset has no header")
                })?
                .get(n)
                .copied()
                .ok_or_else(|| format!("column '{n}' not found in header")),
        }
    }

    fn field(&self, rec: &StringRecord, spec: &ColumnSpec) -> Result<String, String> {
        let i = self.pos(spec)?;
        Ok(rec.get(i).unwrap_or("").to_string())
    }

    fn opt_field(&self, rec: &StringRecord, spec: &Option<ColumnSpec>) -> Option<String> {
        let spec = spec.as_ref()?;
        let v = self.field(rec, spec).ok()?;
        (!v.is_empty()).then_some(v)
    }

    /// Project one record into a normalized [`RawTriple`].
    pub fn resolve(&self, rec: &StringRecord) -> Result<RawTriple, String> {
        let dedup_values = self
            .id
            .dedup_columns
            .iter()
            .map(|s| self.field(rec, s))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(RawTriple {
            source: self.field(rec, &self.columns.source)?,
            relation: self.field(rec, &self.columns.relation)?,
            target: self.field(rec, &self.columns.target)?,
            source_label: self.opt_field(rec, &self.columns.source_label),
            target_label: self.opt_field(rec, &self.columns.target_label),
            relation_label: self.opt_field(rec, &self.columns.relation_label),
            dedup_values,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DatasetConfig;

    fn cfg_by_name() -> DatasetConfig {
        toml::from_str(
            r#"
name='t'
db_path='d'
[input]
path='p'
[columns]
source="n1"
relation="rel"
target="n2"
source_label="n1;label"
[id]
dedup_columns=["src"]
"#,
        )
        .unwrap()
    }

    #[test]
    fn resolves_by_name_with_header() {
        let cfg = cfg_by_name();
        let header = StringRecord::from(vec!["n1", "rel", "n2", "n1;label", "src"]);
        let r = Resolver::new(&cfg, Some(&header)).unwrap();
        let rec = StringRecord::from(vec!["/c/cat", "/r/IsA", "/c/animal", "cat", "wn"]);
        let t = r.resolve(&rec).unwrap();
        assert_eq!(t.source, "/c/cat");
        assert_eq!(t.relation, "/r/IsA");
        assert_eq!(t.target, "/c/animal");
        assert_eq!(t.source_label.as_deref(), Some("cat"));
        assert_eq!(t.target_label, None);
        assert_eq!(t.dedup_values, vec!["wn".to_string()]);
    }

    #[test]
    fn missing_named_column_errors() {
        let cfg = cfg_by_name();
        let header = StringRecord::from(vec!["wrong", "cols"]);
        assert!(Resolver::new(&cfg, Some(&header)).is_err());
    }

    #[test]
    fn resolves_by_index_without_header() {
        let cfg: DatasetConfig = toml::from_str(
            "name='t'\ndb_path='d'\n[input]\npath='p'\nhas_header=false\n[columns]\nsource=0\nrelation=1\ntarget=2\n",
        )
        .unwrap();
        let r = Resolver::new(&cfg, None).unwrap();
        let rec = StringRecord::from(vec!["a", "/r/Rel", "b"]);
        let t = r.resolve(&rec).unwrap();
        assert_eq!(
            (t.source.as_str(), t.relation.as_str(), t.target.as_str()),
            ("a", "/r/Rel", "b")
        );
    }

    #[test]
    fn name_spec_without_header_errors() {
        let cfg = cfg_by_name();
        assert!(Resolver::new(&cfg, None).is_err());
    }
}
