use super::*;
use std::io::Write;

#[derive(Serialize, Deserialize)]
pub(super) struct Draft {
    base: Option<String>,
    pub(super) record: Record,
}

impl Repository {
    /// Opt in to editing private drafts inside the Git directory.
    pub fn init(&self) -> Result<(), Error> {
        self.cache_directory(true)?;
        Ok(())
    }

    pub(super) fn cache_directory(&self, create: bool) -> Result<Option<PathBuf>, Error> {
        let output = self.git(&["rev-parse", "--git-path", "foundry"])?;
        let path = self.root.join(git_line(&output)?);
        if create {
            ensure_directory(&path, true)?;
        }
        match ensure_directory(&path, false) {
            Ok(()) => Ok(Some(path)),
            Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub(super) fn read_draft(&self, path: &str) -> Result<Option<Draft>, Error> {
        let Some(cache) = self.cache_directory(false)? else {
            return Ok(None);
        };
        let file = cache.join(draft_name(path));
        let Some(bytes) = read_record_file(&file)? else {
            return Ok(None);
        };
        let draft: Draft = serde_json::from_slice(&bytes)?;
        self.validate_draft(path, &draft)?;
        Ok(Some(draft))
    }

    pub(super) fn write_draft(&self, record: &Record) -> Result<bool, Error> {
        let Some(cache) = self.cache_directory(false)? else {
            return Ok(false);
        };
        let path = snapshot_path(&record.path);
        let base = self.entry(&path, Revision::Index)?;
        let bytes = serde_json::to_vec(&serde_json::json!({"base": base, "record": record}))?;
        check_size(bytes.len() as u64)?;
        atomic_write(&cache.join(draft_name(&record.path)), &bytes)?;
        Ok(true)
    }

    pub(super) fn add_draft_paths(
        &self,
        paths: &mut std::collections::BTreeSet<String>,
    ) -> Result<(), Error> {
        let Some(cache) = self.cache_directory(false)? else {
            return Ok(());
        };
        for item in fs::read_dir(cache)? {
            let item = item?;
            let name = item.file_name();
            if !name
                .to_str()
                .is_some_and(|name| name.ends_with(".draft.json"))
            {
                continue;
            }
            if let Some(bytes) = read_record_file(&item.path())? {
                let draft: Draft = serde_json::from_slice(&bytes)?;
                validate_path(&draft.record.path)?;
                if name != std::ffi::OsStr::new(&draft_name(&draft.record.path)) {
                    return Err(Error::Conflict(
                        "Draft filename does not match its source path".into(),
                    ));
                }
                paths.insert(draft.record.path);
            }
        }
        Ok(())
    }

    fn validate_draft(&self, path: &str, draft: &Draft) -> Result<(), Error> {
        let metadata = snapshot_path(path);
        let current = self.entry(&metadata, Revision::Index)?;
        if current == draft.base {
            return Ok(());
        }
        let bytes = record_bytes(&draft.record)?;
        if self.read_snapshot(&metadata, Revision::Index)?.as_deref() == Some(bytes.as_slice()) {
            return Ok(());
        }
        Err(Error::Conflict(format!(
            "The staged snapshot changed while a draft existed for {path:?}"
        )))
    }

    /// Stage all local drafts in one Git index update.
    pub fn sync(&self) -> Result<usize, Error> {
        let _lock = self.write_lock()?;
        let Some(cache) = self.cache_directory(false)? else {
            return Ok(0);
        };
        let index_path = self.git(&["rev-parse", "--git-path", "index"])?;
        let index = self.root.join(git_line(&index_path)?);
        let mut index_lock = IndexLock::acquire(&index)?;
        let mut changes = BTreeMap::new();
        for item in fs::read_dir(cache)? {
            let item = item?;
            let name = item.file_name();
            if !name
                .to_str()
                .is_some_and(|name| name.ends_with(".draft.json"))
            {
                continue;
            }
            let bytes = read_record_file(&item.path())?
                .ok_or_else(|| Error::Conflict("Draft disappeared".into()))?;
            let draft: Draft = serde_json::from_slice(&bytes)?;
            let path = &draft.record.path;
            validate_path(path)?;
            if name != std::ffi::OsStr::new(&draft_name(path)) {
                return Err(Error::Conflict(
                    "Draft filename does not match its source path".into(),
                ));
            }
            let record = self.get(path, Revision::Index)?;
            if record.status != "fresh" {
                return Err(Error::Conflict(format!(
                    "Staged source and draft differ for {path:?}"
                )));
            }
            let metadata = snapshot_path(path);
            let bytes = record_bytes(&record)?;
            let oid = self.git_input(
                git_command(&self.root).args(["hash-object", "-w", "--stdin"]),
                &bytes,
            )?;
            changes.insert(metadata, (git_line(&oid)?.to_owned(), item.path()));
        }
        if changes.is_empty() {
            return Ok(0);
        }
        let mut input = Vec::new();
        for (path, (oid, _)) in &changes {
            write!(input, "100644 {oid}\t{path}\0")?;
        }
        let parent = index.parent().expect("Git index directory");
        let temporary = tempfile::tempdir_in(parent)?;
        let candidate = temporary.path().join("index");
        match fs::copy(&index, &candidate) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        self.git_input(
            git_command(&self.root)
                .env("GIT_INDEX_FILE", &candidate)
                .args(["update-index", "-z", "--index-info"]),
            &input,
        )?;
        let mut absent = Vec::new();
        for path in changes.keys() {
            match fs::symlink_metadata(self.root.join(path)) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    absent.extend_from_slice(path.as_bytes());
                    absent.push(0);
                }
                Err(error) => return Err(error.into()),
                Ok(_) => {}
            }
        }
        if !absent.is_empty() {
            self.git_input(
                git_command(&self.root)
                    .env("GIT_INDEX_FILE", &candidate)
                    .args(["update-index", "--skip-worktree", "-z", "--stdin"]),
                &absent,
            )?;
        }
        index_lock.publish(&index, &candidate)?;
        for (_, draft) in changes.values() {
            fs::remove_file(draft)?;
        }
        Ok(changes.len())
    }

    pub(super) fn git_input(&self, command: &mut Command, input: &[u8]) -> Result<Vec<u8>, Error> {
        let mut file = tempfile::tempfile()?;
        file.write_all(input)?;
        use io::Seek;
        file.rewind()?;
        let output = command.stdin(file).output()?;
        if !output.status.success() {
            return Err(Error::Unavailable(
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            ));
        }
        Ok(output.stdout)
    }
}

fn draft_name(path: &str) -> String {
    format!(
        "{:x}.draft.json",
        Sha256::digest(path_bytes(path).expect("validated Git path"))
    )
}

pub(super) struct IndexLock {
    path: PathBuf,
    file: Option<fs::File>,
}

impl IndexLock {
    pub(super) fn acquire(index: &Path) -> Result<Self, Error> {
        Self::acquire_with_marker(index, None, false)
    }

    pub(super) fn acquire_with_marker(
        index: &Path,
        marker: Option<&[u8]>,
        recover: bool,
    ) -> Result<Self, Error> {
        let mut path = index.as_os_str().to_owned();
        path.push(".lock");
        let path = PathBuf::from(path);
        if recover && let Some(marker) = marker {
            let ours = fs::symlink_metadata(&path).ok().is_some_and(|info| {
                info.is_file() && !is_link(&info) && info.len() == marker.len() as u64
            }) && fs::read(&path).ok().as_deref() == Some(marker);
            if ours {
                fs::remove_file(&path)?;
            }
        }
        let file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| {
                if error.kind() == io::ErrorKind::AlreadyExists {
                    Error::Conflict("Git index is already locked".into())
                } else {
                    error.into()
                }
            })?;
        let mut lock = Self {
            path,
            file: Some(file),
        };
        if let Some(marker) = marker {
            let file = lock.file.as_mut().expect("index lock file");
            file.write_all(marker)?;
            file.sync_all()?;
        }
        Ok(lock)
    }

    pub(super) fn publish(&mut self, index: &Path, candidate: &Path) -> Result<(), Error> {
        fs::OpenOptions::new()
            .write(true)
            .open(candidate)?
            .sync_all()?;
        fs::rename(candidate, index)?;
        Ok(())
    }
}

impl Drop for IndexLock {
    fn drop(&mut self) {
        drop(self.file.take());
        let _ = fs::remove_file(&self.path);
    }
}
