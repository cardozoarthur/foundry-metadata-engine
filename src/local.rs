use super::*;

pub struct LocalTags {
    directory: PathBuf,
}

impl LocalTags {
    pub fn open() -> Result<Self, Error> {
        let base = user_cache()
            .filter(|path| path.is_absolute())
            .ok_or_else(|| {
                Error::Unavailable("A per-user cache directory is unavailable".into())
            })?;
        let directory = base.join("foundry-meta");
        fs::create_dir_all(&base)?;
        ensure_directory(&directory, true)?;
        Ok(Self { directory })
    }

    pub fn get(&self, file: &Path) -> Result<BTreeMap<String, Value>, Error> {
        let path = self.record_path(file)?;
        self.read(&path)
    }

    pub fn set(&self, file: &Path, key: &str, value: Option<Value>) -> Result<(), Error> {
        if key.is_empty() || key.chars().any(char::is_control) {
            return Err(Error::Invalid("Invalid tag key".into()));
        }
        let path = self.record_path(file)?;
        let _lock = WriteLock::acquire(path.with_extension("lock"))?;
        let mut values = self.read(&path)?;
        match value {
            Some(value) => {
                values.insert(key.into(), value);
            }
            None => {
                values.remove(key);
            }
        }
        let bytes = serde_json::to_vec(&values)?;
        check_size(bytes.len() as u64)?;
        atomic_write(&path, &bytes)
    }

    fn read(&self, path: &Path) -> Result<BTreeMap<String, Value>, Error> {
        read_record_file(path)?.map_or_else(
            || Ok(BTreeMap::new()),
            |bytes| Ok(serde_json::from_slice(&bytes)?),
        )
    }

    fn record_path(&self, file: &Path) -> Result<PathBuf, Error> {
        let info = fs::symlink_metadata(file)?;
        if !info.is_file() || is_link(&info) {
            return Err(Error::Invalid("Local tags require a regular file".into()));
        }
        let qualified = file.canonicalize()?;
        let hash = Sha256::digest(qualified.as_os_str().as_encoded_bytes());
        Ok(self.directory.join(format!("{hash:x}.json")))
    }
}

fn user_cache() -> Option<PathBuf> {
    #[cfg(windows)]
    return std::env::var_os("LOCALAPPDATA").map(PathBuf::from);

    #[cfg(target_os = "macos")]
    return std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Caches"));

    #[cfg(not(any(windows, target_os = "macos")))]
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
}
