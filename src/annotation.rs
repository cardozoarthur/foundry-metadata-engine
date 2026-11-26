use super::*;
use serde_json::json;

pub enum Annotation<'a> {
    Description(Option<&'a str>),
    Contract {
        symbol: &'a str,
        value: Option<&'a Value>,
    },
}

pub enum AnnotationSource<'a> {
    Manual,
    Inferred {
        extractor_version: &'a str,
        confidence: f64,
    },
}

impl Repository {
    /// Write a semantic field against an explicitly selected staged blob.
    pub fn annotate(
        &self,
        path: &str,
        expected: &str,
        annotation: Annotation<'_>,
        source: AnnotationSource<'_>,
    ) -> Result<(), Error> {
        use Annotation::{Contract, Description};
        let _lock = self.write_lock()?;
        let mut record = self.get(path, Revision::Index)?;
        let oid = self
            .entry(path, Revision::Index)?
            .ok_or_else(|| Error::Unavailable("Source is absent from the Git index".into()))?;
        let actual = self.hash_blob(&oid)?;
        if expected != actual {
            return Err(Error::Conflict(
                "The staged source changed since it was read".into(),
            ));
        }
        let removing = matches!(
            &annotation,
            Description(None) | Contract { value: None, .. }
        );
        if !removing
            && (record.status == "stale"
                || record.git_blob_oid != oid
                || record.content_sha256 != actual)
        {
            return Err(Error::Conflict(
                "Clear or refresh obsolete semantic fields before annotating".into(),
            ));
        }
        let provenance = match source {
            AnnotationSource::Manual => json!({"source": "manual", "content_sha256": actual}),
            AnnotationSource::Inferred {
                extractor_version,
                confidence,
            } => {
                if extractor_version.is_empty() || !(0.0..=1.0).contains(&confidence) {
                    return Err(Error::Invalid(
                        "Inference requires a version and confidence between 0 and 1".into(),
                    ));
                }
                json!({"source": "inferred", "content_sha256": actual,
                    "extractor_version": extractor_version, "confidence": confidence})
            }
        };
        let key = match annotation {
            Description(text) => {
                if text.is_some_and(|text| text.len() > 1024) {
                    return Err(Error::Invalid("Description exceeds 1024 bytes".into()));
                }
                record.description = text.map(str::to_owned);
                "description".into()
            }
            Contract { symbol, value } => {
                if symbol.is_empty() || symbol.chars().any(char::is_control) {
                    return Err(Error::Invalid("Invalid contract symbol".into()));
                }
                if let Some(value) = value {
                    if !value.is_object() {
                        return Err(Error::Invalid("A contract must be a JSON object".into()));
                    }
                    record.contracts.insert(symbol.into(), value.clone());
                } else {
                    record.contracts.remove(symbol);
                }
                format!("contracts/{symbol}")
            }
        };
        if removing {
            record.provenance.remove(&key);
        } else {
            record.provenance.insert(key, provenance);
        }
        if record.status == "missing" {
            record.status = "fresh".into();
        }
        self.persist_record(&record)
    }
}
