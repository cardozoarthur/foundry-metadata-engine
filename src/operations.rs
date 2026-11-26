use super::*;
use serde_json::json;

impl Repository {
    pub fn status(&self, reference: Option<&str>) -> Result<Value, Error> {
        let resolved = reference
            .map(|reference| self.resolve_commit(reference))
            .transpose()?;
        let revision = resolved
            .as_deref()
            .map_or(Revision::Index, Revision::Commit);
        let mut records = Vec::new();
        for path in self.record_paths(revision)? {
            if self.entry(&path, revision)?.is_none() {
                records.push(json!({"path": path, "status": "orphaned"}));
            } else {
                let record = self.get(&path, revision)?;
                records.push(json!({"path": path, "status": record.status}));
            }
        }
        Ok(
            json!({"schema_version": 1, "git_object_format": self.object_format, "records": records, "portable_path_collisions": self.path_collisions(revision)?}),
        )
    }

    /// Publish a validated commit through a configured Git remote.
    pub fn push(&self, remote: &str, branch: &str) -> Result<(), Error> {
        let _lock = self.write_lock()?;
        let mut drafts = std::collections::BTreeSet::new();
        self.add_draft_paths(&mut drafts)?;
        if !drafts.is_empty() {
            return Err(Error::Conflict(
                "Run sync and commit the metadata drafts before pushing".into(),
            ));
        }
        self.validate_destination(remote, branch)?;
        let commit = self.resolve_commit("HEAD")?;
        self.validate_commit(&commit)?;
        let staged = self.git(&[
            "diff",
            "--cached",
            "--name-only",
            "--no-ext-diff",
            &commit,
            "--",
            ".metadata",
        ])?;
        if !staged.is_empty() {
            return Err(Error::Conflict(
                "Commit the staged metadata changes before pushing".into(),
            ));
        }
        drop(_lock);
        self.push_selected(remote, branch, &commit)
    }

    pub(super) fn validate_destination(&self, remote: &str, branch: &str) -> Result<(), Error> {
        let remotes = self.git(&["remote"])?;
        if !git_line(&remotes)?
            .lines()
            .any(|configured| configured == remote)
        {
            return Err(Error::Invalid("Expected a configured Git remote".into()));
        }
        let destination = format!("refs/heads/{branch}");
        let check = git_command(&self.root)
            .args(["check-ref-format", &destination])
            .status()?;
        if !check.success() {
            return Err(Error::Invalid("Invalid destination branch".into()));
        }
        Ok(())
    }

    pub(super) fn push_selected(
        &self,
        remote: &str,
        branch: &str,
        commit: &str,
    ) -> Result<(), Error> {
        let config = format!("remote.{remote}.mirror=false");
        let destination = format!("refs/heads/{branch}");
        let refspec = format!("{commit}:{destination}");
        let result = git_command(&self.root)
            .args([
                "-c",
                &config,
                "-c",
                "push.followTags=false",
                "push",
                "--",
                remote,
                &refspec,
            ])
            .status()?;
        if !result.success() {
            return Err(Error::Unavailable("Git rejected the push".into()));
        }
        Ok(())
    }

    /// Validate the branch tips announced on the stdin of Git's pre-push hook.
    pub fn check_push(&self, updates: impl io::BufRead) -> Result<(), Error> {
        let mut drafts = std::collections::BTreeSet::new();
        self.add_draft_paths(&mut drafts)?;
        if !drafts.is_empty() {
            return Err(Error::Conflict(
                "Run sync and commit the metadata drafts before pushing".into(),
            ));
        }
        let mut validated = std::collections::BTreeSet::new();
        for line in updates.lines() {
            let line = line?;
            let fields: Vec<_> = line.split_ascii_whitespace().collect();
            let [_, oid, reference, remote_oid] = fields.as_slice() else {
                return Err(Error::Invalid("Invalid pre-push stdin record".into()));
            };
            if !self.valid_oid(oid) || !self.valid_oid(remote_oid) {
                return Err(Error::Invalid("Invalid pre-push object ID".into()));
            }
            if reference.starts_with("refs/heads/")
                && !oid.bytes().all(|byte| byte == b'0')
                && validated.insert((*oid).to_owned())
            {
                self.validate_commit(oid)?;
                self.require_snapshot_coverage(oid)?;
            }
        }
        Ok(())
    }

    fn require_snapshot_coverage(&self, commit: &str) -> Result<(), Error> {
        let revision = Revision::Commit(commit);
        let indexed = self.record_paths(revision)?;
        let tree = self.git(&["ls-tree", "--full-tree", "-r", "-z", commit])?;
        for entry in tree
            .split(|byte| *byte == 0)
            .filter(|entry| !entry.is_empty())
        {
            if !(entry.starts_with(b"100644 ") || entry.starts_with(b"100755 ")) {
                continue;
            }
            let tab = entry
                .iter()
                .position(|byte| *byte == b'\t')
                .ok_or_else(|| Error::Unavailable("Invalid Git tree entry".into()))?;
            let path = canonical_path(&entry[tab + 1..]);
            if !path.starts_with(".metadata/") && !indexed.contains(&path) {
                return Err(Error::Conflict(format!(
                    "Snapshot missing for {path:?}; use foundry-meta push --prepare REMOTE BRANCH"
                )));
            }
        }
        Ok(())
    }
    pub(super) fn validate_commit(&self, commit: &str) -> Result<(), Error> {
        let report = self.status(Some(commit))?;
        if report["records"]
            .as_array()
            .is_some_and(|records| records.iter().any(|record| record["status"] != "fresh"))
        {
            return Err(Error::Conflict(
                "Selected commit contains stale or orphaned metadata".into(),
            ));
        }
        Ok(())
    }

    /// Refresh supported and unsupported regular files currently in the index.
    pub fn scan(&self) -> Result<Vec<String>, Error> {
        let index = self.git(&["ls-files", "--stage", "-z"])?;
        let mut refreshed = Vec::new();
        for entry in index
            .split(|byte| *byte == 0)
            .filter(|entry| !entry.is_empty())
        {
            let Some(tab) = entry.iter().position(|byte| *byte == b'\t') else {
                return Err(Error::Unavailable("Invalid Git index entry".into()));
            };
            let raw_path = &entry[tab + 1..];
            if raw_path.starts_with(b".metadata/") {
                continue;
            }
            let path = canonical_path(raw_path);
            let header = git_line(&entry[..tab])?;
            let regular = header.starts_with("100644 ") || header.starts_with("100755 ");
            if regular && header.ends_with(" 0") {
                self.refresh(&path)?;
                refreshed.push(path.to_owned());
            }
        }
        Ok(refreshed)
    }
    pub fn doctor(&self) -> Result<Value, Error> {
        let mut report = self.status(None)?;
        report["git"] = json!(git_line(&self.git(&["--version"])?)?);
        report["private_drafts_enabled"] = json!(self.cache_directory(false)?.is_some());
        report["native_projection"] = match NativeStorage.probe(&self.root) {
            Ok(true) => json!("available"),
            Ok(false) => json!("unsupported"),
            Err(_) => json!("git-fallback"),
        };
        Ok(report)
    }

    /// Project snapshots changed since the previous successful HEAD hydration.
    pub fn hydrate(&self) -> Result<BTreeMap<String, &'static str>, Error> {
        let _lock = self.write_lock()?;
        let head = self.resolve_commit("HEAD")?;
        let cache = self.cache_directory(true)?.expect("created cache");
        let checkpoint = cache.join("last-hydrated-head");
        let previous = read_record_file(&checkpoint)?
            .and_then(|bytes| git_line(&bytes).ok().map(str::to_owned))
            .filter(|oid| self.valid_oid(oid))
            .filter(|oid| self.resolve_commit(oid).is_ok());
        if previous.as_deref() == Some(head.as_str()) {
            return Ok(BTreeMap::new());
        }
        let revision = Revision::Commit(&head);
        let paths = match previous {
            None => self.record_paths(revision)?,
            Some(previous) => {
                let mut paths = std::collections::BTreeSet::new();
                let mut snapshots = Vec::new();
                let changed = self.git(&[
                    "diff-tree",
                    "-r",
                    "--no-commit-id",
                    "--no-renames",
                    "--name-only",
                    "-z",
                    &previous,
                    &head,
                    "--",
                ])?;
                for item in changed
                    .split(|byte| *byte == 0)
                    .filter(|item| !item.is_empty())
                {
                    let path = canonical_path(item);
                    if let Some(name) = path.strip_prefix(".metadata/") {
                        if name
                            .strip_suffix(".json")
                            .is_some_and(|hash| is_hex(hash, 64))
                            && let Some(oid) = self.entry(&path, revision)?
                        {
                            snapshots.push((path, oid));
                        }
                    } else if validate_path(&path).is_ok()
                        && self.entry(&snapshot_path(&path), revision)?.is_some()
                    {
                        paths.insert(path.to_owned());
                    }
                }
                self.batch_snapshots(&snapshots, |snapshot, bytes| {
                    let record: Record = serde_json::from_slice(bytes)?;
                    validate_path(&record.path)?;
                    if snapshot_path(&record.path) != snapshot {
                        return Err(Error::Conflict(
                            "Snapshot path does not match its source".into(),
                        ));
                    }
                    paths.insert(record.path);
                    Ok(())
                })?;
                paths
            }
        };
        let conflicts = self.projection_conflicts(revision)?;
        let mut results = BTreeMap::new();
        for path in paths {
            if self.entry(&path, revision)?.is_none() {
                results.insert(path, "orphaned");
                continue;
            }
            let record = self.get(&path, revision)?;
            let projected = if conflicts.contains(&path) {
                "path-conflict"
            } else {
                self.project_record(&record)?
            };
            results.insert(path, projected);
        }
        atomic_write(&checkpoint, head.as_bytes())?;
        Ok(results)
    }
    pub fn reconcile_all(&self) -> Result<BTreeMap<String, &'static str>, Error> {
        let mut results = BTreeMap::new();
        let conflicts = self.projection_conflicts(Revision::Index)?;
        for path in self.record_paths(Revision::Index)? {
            let status = if self.entry(&path, Revision::Index)?.is_none() {
                "orphaned"
            } else {
                if conflicts.contains(&path) {
                    "path-conflict"
                } else {
                    self.project_record(&self.get(&path, Revision::Index)?)?
                }
            };
            results.insert(path, status);
        }
        Ok(results)
    }
}

pub fn clone_repository(
    directory: &Path,
    source: &str,
    destination: &str,
) -> Result<Repository, Error> {
    git_output(directory, &["clone", "--", source, destination])?;
    let repository = Repository::open(directory.join(destination))?;
    repository.init()?;
    Ok(repository)
}
