use super::*;
use serde_json::json;
use std::collections::BTreeSet;

impl Repository {
    /// Build candidate commits without moving the branch, index, or working tree.
    pub fn prepare(&self, remote: &str) -> Result<Value, Error> {
        let configured = self.git(&["remote"])?;
        let remotes: Vec<_> = git_line(&configured)?.lines().collect();
        if !remotes.contains(&remote) {
            return Err(Error::Invalid("Expected a configured Git remote".into()));
        }
        let symbolic = self.git(&["symbolic-ref", "HEAD"])?;
        let branch = git_line(&symbolic)?;
        let head = self.resolve_commit("HEAD")?;
        let shallow = self.git(&["rev-parse", "--is-shallow-repository"])?;
        if git_line(&shallow)? != "false" {
            return Err(Error::Conflict(
                "Prepare requires complete local history".into(),
            ));
        }
        let graft = self.git(&["rev-parse", "--git-path", "info/grafts"])?;
        if self.root.join(git_line(&graft)?).exists() {
            return Err(Error::Conflict(
                "Prepare requires an unmodified Git commit graph".into(),
            ));
        }
        let mut public = BTreeSet::new();
        for name in remotes {
            let advertisements = self.git(&["ls-remote", "--refs", "--", name])?;
            // A distinct push URL can expose a different set of published commits.
            let push_urls = self.git(&["remote", "get-url", "--push", "--all", name])?;
            let fetch_url = self.git(&["remote", "get-url", name])?;
            self.add_advertised_commits(&advertisements, &mut public)?;
            for url in git_line(&push_urls)?.lines() {
                if url != git_line(&fetch_url)? {
                    let advertisements =
                        self.git(&["ls-remote", "--refs", "--", url]).map_err(|_| {
                            Error::Unavailable(
                                "Unable to inspect the configured push endpoint".into(),
                            )
                        })?;
                    self.add_advertised_commits(&advertisements, &mut public)?;
                }
            }
        }
        let mut exclusions = String::new();
        for commit in public {
            exclusions.push('^');
            exclusions.push_str(&commit);
            exclusions.push('\n');
        }
        let order = self.git_input(
            git_command(&self.root).args(["rev-list", "--topo-order", "--reverse", "--stdin"]),
            format!("{head}\n{exclusions}").as_bytes(),
        )?;
        let shared = self.shared_commits(branch, &exclusions)?;
        let temporary = tempfile::tempdir()?;
        let index = temporary.path().join("index");
        let mut replacements = BTreeMap::new();
        for oid in git_line(&order)?.lines() {
            let candidate = self.prepare_commit(oid, &index, &replacements)?;
            if candidate != oid {
                if shared.contains(oid) {
                    return Err(Error::Conflict(format!(
                        "A different local ref also reaches {oid}"
                    )));
                }
                replacements.insert(oid.to_owned(), candidate);
            }
        }
        Ok(json!({
            "schema_version": 1,
            "branch": branch,
            "old_head": head,
            "candidate_head": replacements.get(&head).unwrap_or(&head),
            "replacements": replacements,
            "refs_updated": false
        }))
    }

    fn add_advertised_commits(
        &self,
        output: &[u8],
        public: &mut BTreeSet<String>,
    ) -> Result<(), Error> {
        for line in git_line(output)?.lines() {
            let (oid, _) = line
                .split_once('\t')
                .filter(|(oid, _)| self.valid_oid(oid))
                .ok_or_else(|| Error::Unavailable("Invalid Git advertisement".into()))?;
            let dereferenced = format!("{oid}^{{}}");
            let kind = self.git(&["cat-file", "-t", &dereferenced]).map_err(|_| {
                Error::Conflict(
                    "A published object is missing locally; fetch remote refs and tags".into(),
                )
            })?;
            if git_line(&kind)? == "commit" {
                public.insert(self.resolve_commit(oid)?);
            }
        }
        Ok(())
    }

    fn shared_commits(&self, branch: &str, exclusions: &str) -> Result<BTreeSet<String>, Error> {
        let refs = self.git(&["for-each-ref", "--format=%(refname)"])?;
        let mut other_heads = String::new();
        for reference in git_line(&refs)?
            .lines()
            .filter(|reference| *reference != branch)
        {
            let dereferenced = format!("{reference}^{{}}");
            let kind = self.git(&["cat-file", "-t", &dereferenced])?;
            if git_line(&kind)? == "commit" {
                other_heads.push_str(&self.resolve_commit(reference)?);
                other_heads.push('\n');
            }
        }
        if other_heads.is_empty() {
            return Ok(BTreeSet::new());
        }
        other_heads.push_str(exclusions);
        let commits = self.git_input(
            git_command(&self.root).args(["rev-list", "--stdin"]),
            other_heads.as_bytes(),
        )?;
        Ok(git_line(&commits)?.lines().map(str::to_owned).collect())
    }

    fn prepare_commit(
        &self,
        oid: &str,
        index: &Path,
        replacements: &BTreeMap<String, String>,
    ) -> Result<String, Error> {
        let original = self.git(&["cat-file", "commit", oid])?;
        let separator = original
            .windows(2)
            .position(|window| window == b"\n\n")
            .ok_or_else(|| Error::Conflict("Invalid Git commit headers".into()))?;
        let header = &original[..separator];
        let first = header
            .split(|byte| *byte == b'\n')
            .next()
            .unwrap_or_default();
        let original_tree = first
            .strip_prefix(b"tree ")
            .and_then(|tree| std::str::from_utf8(tree).ok())
            .filter(|tree| self.valid_oid(tree))
            .ok_or_else(|| Error::Conflict("Invalid Git tree header".into()))?;
        let mut changes = self.historical_records(oid)?;
        let zero = "0".repeat(self.object_format_len());
        for path in self.record_paths(Revision::Commit(oid))? {
            if self.entry(&path, Revision::Commit(oid))?.is_none() {
                use io::Write;
                write!(changes, "0 {zero}\t{}\0", snapshot_path(&path))?;
            }
        }
        let candidate_tree;
        let tree = if changes.is_empty() {
            original_tree
        } else {
            self.index_command(index)
                .args(["read-tree", original_tree])
                .status()?
                .exit_ok_compatible("read-tree")?;
            self.git_input(
                self.index_command(index)
                    .args(["update-index", "-z", "--index-info"]),
                &changes,
            )?;
            let output = self.index_command(index).arg("write-tree").output()?;
            output.status.exit_ok_compatible("write-tree")?;
            candidate_tree = git_line(&output.stdout)?.to_owned();
            let paths = self.git(&[
                "diff-tree",
                "-r",
                "--no-commit-id",
                "--no-renames",
                "--name-only",
                "-z",
                original_tree,
                &candidate_tree,
                "--",
            ])?;
            if paths
                .split(|byte| *byte == 0)
                .any(|path| !path.is_empty() && !path.starts_with(b".metadata/"))
            {
                return Err(Error::Conflict("Candidate tree changed code paths".into()));
            }
            &candidate_tree
        };
        let mut new_header = Vec::new();
        let mut signed = false;
        for line in header.split(|byte| *byte == b'\n') {
            if line.starts_with(b"gpgsig ")
                || line.starts_with(b"gpgsig-sha256 ")
                || line.starts_with(b"mergetag ")
            {
                signed = true;
            }
            if line.starts_with(b"tree ") {
                new_header.extend_from_slice(b"tree ");
                new_header.extend_from_slice(tree.as_bytes());
            } else if let Some(parent) = line
                .strip_prefix(b"parent ")
                .and_then(|parent| std::str::from_utf8(parent).ok())
                .and_then(|parent| replacements.get(parent))
            {
                new_header.extend_from_slice(b"parent ");
                new_header.extend_from_slice(parent.as_bytes());
            } else {
                new_header.extend_from_slice(line);
            }
            new_header.push(b'\n');
        }
        if &new_header[..new_header.len() - 1] == header {
            return Ok(oid.to_owned());
        }
        if signed {
            return Err(Error::Conflict(format!(
                "Refusing to reconstruct signed commit {oid}"
            )));
        }
        new_header.extend_from_slice(&original[separator + 1..]);
        let output = self.git_input(
            git_command(&self.root).args(["hash-object", "-w", "-t", "commit", "--stdin"]),
            &new_header,
        )?;
        Ok(git_line(&output)?.to_owned())
    }

    fn historical_records(&self, oid: &str) -> Result<Vec<u8>, Error> {
        use io::Write;
        let mut changes = Vec::new();
        let entries = self.git(&["ls-tree", "--full-tree", "-r", "-z", oid])?;
        for entry in entries
            .split(|byte| *byte == 0)
            .filter(|entry| !entry.is_empty())
        {
            let tab = entry
                .iter()
                .position(|byte| *byte == b'\t')
                .ok_or_else(|| Error::Unavailable("Invalid Git tree entry".into()))?;
            let header = git_line(&entry[..tab])?;
            let path = canonical_path(&entry[tab + 1..]);
            if path.starts_with(".metadata/")
                || !(header.starts_with("100644 ") || header.starts_with("100755 "))
            {
                continue;
            }
            let revision = Revision::Commit(oid);
            let mut record = self.get(&path, revision)?;
            match record.status.as_str() {
                "fresh" => continue,
                "missing" => record.status = "fresh".into(),
                _ => {
                    return Err(Error::Conflict(format!(
                        "Historical snapshot is stale for {path:?} at {oid}"
                    )));
                }
            }
            let bytes = record_bytes(&record)?;
            let output = self.git_input(
                git_command(&self.root).args(["hash-object", "-w", "--stdin"]),
                &bytes,
            )?;
            let metadata_oid = git_line(&output)?;
            write!(changes, "100644 {metadata_oid}\t{}\0", snapshot_path(&path))?;
        }
        Ok(changes)
    }

    pub(super) fn index_command(&self, index: &Path) -> Command {
        let mut command = git_command(&self.root);
        command.env("GIT_INDEX_FILE", index);
        command
    }
}

trait GitStatus {
    fn exit_ok_compatible(self, operation: &str) -> Result<(), Error>;
}

impl GitStatus for std::process::ExitStatus {
    fn exit_ok_compatible(self, operation: &str) -> Result<(), Error> {
        if self.success() {
            Ok(())
        } else {
            Err(Error::Unavailable(format!("Git {operation} failed")))
        }
    }
}
