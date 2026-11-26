use super::*;
use serde_json::json;

pub struct Search<'a> {
    pub query: &'a str,
    pub tag: Option<(&'a str, &'a Value)>,
    pub language: Option<&'a str>,
    pub prefix: Option<&'a str>,
    pub revision: Option<&'a str>,
    pub limit: usize,
    pub bytes: usize,
    pub offset: usize,
}

impl Default for Search<'_> {
    fn default() -> Self {
        Self {
            query: "",
            tag: None,
            language: None,
            prefix: None,
            revision: None,
            limit: 8,
            bytes: 8000,
            offset: 0,
        }
    }
}
#[derive(Serialize)]
pub struct Match {
    pub path: String,
    pub language: Option<String>,
    pub status: String,
    pub score: u32,
    pub reasons: Vec<&'static str>,
}

#[derive(Serialize)]
pub struct SearchPage {
    pub items: Vec<Match>,
    pub truncated: bool,
    pub next_cursor: Option<usize>,
    pub estimated_tokens: usize,
}

impl Repository {
    pub fn search(&self, options: Search<'_>) -> Result<SearchPage, Error> {
        // ASCII and non-ASCII case folding is deterministic across platforms.
        let terms: Vec<_> = options
            .query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        let commit = options
            .revision
            .map(|reference| self.resolve_commit(reference))
            .transpose()?;
        let revision = commit.as_deref().map_or(Revision::Index, Revision::Commit);
        let mut entries = Vec::new();
        for path in self.record_paths(revision)? {
            if options
                .prefix
                .is_some_and(|prefix| !path.starts_with(prefix))
                || self.entry(&path, revision)?.is_none()
            {
                continue;
            }
            let record = self.get(&path, revision)?;
            if options
                .language
                .is_some_and(|language| record.language.as_deref() != Some(language))
                || options
                    .tag
                    .is_some_and(|(key, value)| record.tags.get(key) != Some(value))
            {
                continue;
            }
            let mut score = 0;
            let mut reasons = Vec::new();
            let mut fields = vec![
                ("path", path.to_lowercase(), 10),
                ("tags", json!(record.tags).to_string().to_lowercase(), 8),
            ];
            if record.status == "fresh" {
                fields.extend([
                    (
                        "symbols",
                        json!(record.symbols).to_string().to_lowercase(),
                        7,
                    ),
                    (
                        "exports",
                        json!(record.exports).to_string().to_lowercase(),
                        7,
                    ),
                    (
                        "imports",
                        json!(record.imports).to_string().to_lowercase(),
                        4,
                    ),
                    (
                        "description",
                        record.description.unwrap_or_default().to_lowercase(),
                        3,
                    ),
                    (
                        "contracts",
                        json!(record.contracts).to_string().to_lowercase(),
                        3,
                    ),
                ]);
            }
            for (field, text, weight) in fields {
                let count = terms
                    .iter()
                    .filter(|term| text.contains(term.as_str()))
                    .count() as u32;
                if count > 0 {
                    score += count.saturating_mul(weight);
                    reasons.push(field);
                }
            }
            if score > 0 || terms.is_empty() {
                entries.push(Match {
                    path,
                    language: record.language,
                    status: record.status,
                    score,
                    reasons,
                });
            }
        }
        entries.sort_by(|left, right| {
            right
                .score
                .cmp(&left.score)
                .then_with(|| left.path.cmp(&right.path))
        });
        let total = entries.len();
        let mut page = SearchPage {
            items: Vec::new(),
            truncated: false,
            next_cursor: None,
            estimated_tokens: 0,
        };
        for entry in entries.into_iter().skip(options.offset).take(options.limit) {
            page.items.push(entry);
            page.update_size(total, options.offset)?;
            if serde_json::to_vec(&page)?.len() + 1 > options.bytes {
                page.items.pop();
                break;
            }
        }
        page.update_size(total, options.offset)?;
        if serde_json::to_vec(&page)?.len() + 1 > options.bytes {
            return Err(Error::Invalid("Output budget is too small".into()));
        }
        Ok(page)
    }

    pub(super) fn record_paths(
        &self,
        revision: Revision<'_>,
    ) -> Result<std::collections::BTreeSet<String>, Error> {
        let mut paths = std::collections::BTreeSet::new();
        let files = match revision {
            Revision::Index => self.git(&["ls-files", "--stage", "-z", "--", ".metadata"])?,
            Revision::Commit(oid) => {
                self.git(&["ls-tree", "--full-tree", "-r", "-z", oid, "--", ".metadata"])?
            }
        };
        let mut entries = Vec::new();
        for entry in files
            .split(|byte| *byte == 0)
            .filter(|entry| !entry.is_empty())
        {
            let tab = entry
                .iter()
                .position(|byte| *byte == b'\t')
                .ok_or_else(|| Error::Unavailable("Invalid Git snapshot entry".into()))?;
            let Ok(path) = std::str::from_utf8(&entry[tab + 1..]) else {
                continue;
            };
            if !path
                .strip_prefix(".metadata/")
                .and_then(|name| name.strip_suffix(".json"))
                .is_some_and(|hash| is_hex(hash, 64))
            {
                continue;
            }
            let fields: Vec<_> = git_line(&entry[..tab])?.split_ascii_whitespace().collect();
            let oid = match (revision, fields.as_slice()) {
                (Revision::Index, ["100644" | "100755", oid, "0"])
                | (Revision::Commit(_), ["100644" | "100755", "blob", oid]) => *oid,
                _ => {
                    return Err(Error::Conflict(
                        "Unmerged or unsupported snapshot entry".into(),
                    ));
                }
            };
            entries.push((path.to_owned(), oid.to_owned()));
        }
        self.batch_snapshots(&entries, |file, bytes| {
            let record: Record = serde_json::from_slice(bytes)?;
            validate_path(&record.path)?;
            if snapshot_path(&record.path) != file {
                return Err(Error::Conflict(
                    "Metadata filename does not match its source path".into(),
                ));
            }
            paths.insert(record.path);
            Ok(())
        })?;
        if matches!(revision, Revision::Index) {
            self.add_draft_paths(&mut paths)?;
            match self.metadata_directory(false) {
                Ok(directory) => {
                    for entry in fs::read_dir(directory)? {
                        let entry = entry?;
                        let name = entry.file_name();
                        let Some(name) = name.to_str() else { continue };
                        if !name
                            .strip_suffix(".json")
                            .is_some_and(|hash| is_hex(hash, 64))
                        {
                            continue;
                        }
                        if let Some(bytes) = read_record_file(&entry.path())? {
                            let record: Record = serde_json::from_slice(&bytes)?;
                            validate_path(&record.path)?;
                            if snapshot_path(&record.path) != format!(".metadata/{name}") {
                                return Err(Error::Conflict(
                                    "Metadata filename does not match its source path".into(),
                                ));
                            }
                            paths.insert(record.path);
                        }
                    }
                }
                Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        Ok(paths)
    }
}

impl SearchPage {
    fn update_size(&mut self, total: usize, offset: usize) -> Result<(), Error> {
        let next = offset.saturating_add(self.items.len());
        self.truncated = next < total;
        self.next_cursor = (self.truncated && !self.items.is_empty()).then_some(next);
        loop {
            let estimate = (serde_json::to_vec(self)?.len() + 1).div_ceil(4);
            if estimate == self.estimated_tokens {
                return Ok(());
            }
            self.estimated_tokens = estimate;
        }
    }
}
