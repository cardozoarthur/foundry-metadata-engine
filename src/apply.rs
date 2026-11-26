use super::*;
use cache::IndexLock;
use std::io::Write;

#[derive(Serialize, Deserialize)]
struct Journal {
    branch: String,
    remote: String,
    destination: String,
    #[serde(alias = "old_head")]
    old: String,
    #[serde(alias = "candidate_head")]
    candidate: String,
    replacements: BTreeMap<String, String>,
}

impl Repository {
    /// Prepare, apply and push private commits. Retry the same command after a rejected push.
    pub fn push_prepared(&self, remote: &str, branch: &str) -> Result<(), Error> {
        self.validate_destination(remote, branch)?;
        let lock = self.write_lock()?;
        let mut drafts = std::collections::BTreeSet::new();
        self.add_draft_paths(&mut drafts)?;
        if !drafts.is_empty() {
            return Err(Error::Conflict(
                "Commit local metadata drafts before preparing history".into(),
            ));
        }
        let cache = self.cache_directory(true)?.expect("created cache");
        let journal_file = cache.join("publication.json");
        let active = self.git(&["symbolic-ref", "HEAD"])?;
        let active = git_line(&active)?;
        let head = self.resolve_commit("HEAD")?;
        let journal = if let Some(bytes) = read_record_file(&journal_file)? {
            let journal: Journal = serde_json::from_slice(&bytes)?;
            if journal.remote != remote
                || journal.destination != branch
                || journal.branch != active
                || (journal.old != head && journal.candidate != head)
                || !self.valid_oid(&journal.old)
                || !self.valid_oid(&journal.candidate)
            {
                return Err(Error::Conflict(
                    "Publication journal targets a different branch, commit or remote".into(),
                ));
            }
            if head == journal.old {
                // An interruption before updating the ref requires a new privacy check.
                let plan = self.prepare(remote)?;
                let current = journal_from_plan(plan, remote, branch)?;
                if current.candidate != journal.candidate {
                    return Err(Error::Conflict(
                        "Published refs have changed since preparation".into(),
                    ));
                }
            }
            journal
        } else {
            let plan = self.prepare(remote)?;
            let journal = journal_from_plan(plan, remote, branch)?;
            if journal.old != head || journal.branch != active {
                return Err(Error::Conflict("HEAD moved during preparation".into()));
            }
            if journal.old == journal.candidate {
                drop(lock);
                return self.push(remote, branch);
            }
            journal
        };
        self.validate_commit(&journal.candidate)?;
        self.apply_publication(&journal, &journal_file, &head)?;
        // Git's existing pre-push hook can call back into foundry-meta.
        drop(lock);
        self.push_selected(remote, branch, &journal.candidate)?;
        let _lock = self.write_lock()?;
        if read_record_file(&journal_file)?.as_deref()
            == Some(serde_json::to_vec(&journal)?.as_slice())
        {
            fs::remove_file(journal_file)?;
        }
        Ok(())
    }

    fn apply_publication(
        &self,
        journal: &Journal,
        journal_file: &Path,
        head: &str,
    ) -> Result<(), Error> {
        let output = self.git(&["rev-parse", "--git-path", "index"])?;
        let index = self.root.join(git_line(&output)?);
        let bytes = serde_json::to_vec(journal)?;
        check_size(bytes.len() as u64)?;
        let recovering = read_record_file(journal_file)?.as_deref() == Some(bytes.as_slice());
        atomic_write(journal_file, &bytes)?;
        let marker = format!("foundry-meta publication {}\n", journal.candidate);
        let mut index_lock =
            IndexLock::acquire_with_marker(&index, Some(marker.as_bytes()), recovering)?;
        let old = &journal.old;
        let new = &journal.candidate;
        let staged = self.git(&[
            "diff",
            "--cached",
            "--name-only",
            "--no-ext-diff",
            old,
            "--",
            ".metadata",
        ])?;
        if !staged.is_empty() {
            let already_updated = self.git(&[
                "diff",
                "--cached",
                "--name-only",
                "--no-ext-diff",
                new,
                "--",
                ".metadata",
            ])?;
            if head == new && already_updated.is_empty() {
                return Ok(());
            }
            return Err(Error::Conflict(
                "The index has independent metadata changes".into(),
            ));
        }
        let changed = self.git(&[
            "diff-tree",
            "-r",
            "--no-commit-id",
            "--no-renames",
            "--name-only",
            "-z",
            old,
            new,
            "--",
            ".metadata",
        ])?;
        let mut updates = Vec::new();
        let mut absent = Vec::new();
        let zero = "0".repeat(self.object_format_len());
        for path in changed
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty())
        {
            let path = std::str::from_utf8(path)
                .map_err(|_| Error::Conflict("Invalid snapshot name".into()))?;
            if self.read_local_snapshot(path)?.is_some() {
                return Err(Error::Conflict(format!(
                    "A materialized snapshot would be replaced: {path:?}"
                )));
            }
            match self.entry(path, Revision::Commit(new))? {
                Some(oid) => {
                    write!(updates, "100644 {oid}\t{path}\0")?;
                    write!(absent, "{path}\0")?;
                }
                None => write!(updates, "0 {zero}\t{path}\0")?,
            }
        }
        let parent = index.parent().expect("Git index directory");
        let temp = tempfile::tempdir_in(parent)?;
        let candidate_index = temp.path().join("index");
        fs::copy(&index, &candidate_index)?;
        if !updates.is_empty() {
            self.git_input(
                self.index_command(&candidate_index)
                    .args(["update-index", "-z", "--index-info"]),
                &updates,
            )?;
        }
        if !absent.is_empty() {
            self.git_input(
                self.index_command(&candidate_index).args([
                    "update-index",
                    "--skip-worktree",
                    "-z",
                    "--stdin",
                ]),
                &absent,
            )?;
        }
        if head == old {
            self.git(&[
                "update-ref",
                "-m",
                "foundry-meta publication",
                &journal.branch,
                new,
                old,
            ])?;
        }
        index_lock.publish(&index, &candidate_index)?;
        Ok(())
    }
}

fn journal_from_plan(plan: Value, remote: &str, destination: &str) -> Result<Journal, Error> {
    let mut fields = plan
        .as_object()
        .cloned()
        .ok_or_else(|| Error::Unavailable("Invalid publication plan".into()))?;
    fields.insert("remote".into(), Value::String(remote.into()));
    fields.insert("destination".into(), Value::String(destination.into()));
    Ok(serde_json::from_value(Value::Object(fields))?)
}
