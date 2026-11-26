mod annotation;
pub use annotation::{Annotation, AnnotationSource};
mod apply;
mod batch;
mod cache;
mod discovery;
pub use discovery::{Match, Search, SearchPage};
mod extract;
mod hooks;
mod lfs;
mod local;
pub use local::LocalTags;
mod operations;
mod paths;
mod publication;
pub use operations::clone_repository;
mod storage;
pub use storage::{NativeStorage, StorageBackend};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fmt, fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const MAX_RECORD_BYTES: usize = 256 * 1024;

#[derive(Debug)]
pub enum Error {
    Invalid(String),
    Unavailable(String),
    Conflict(String),
    Io(io::Error),
    Json(serde_json::Error),
}

impl Error {
    pub fn code(&self) -> u8 {
        match self {
            Self::Invalid(_) => 2,
            Self::Conflict(_) => 4,
            _ => 3,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) | Self::Unavailable(message) | Self::Conflict(message) => {
                f.write_str(message)
            }
            Self::Io(error) => error.fmt(f),
            Self::Json(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

#[derive(Clone, Copy)]
pub enum Revision<'a> {
    Index,
    Commit(&'a str),
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Record {
    pub schema_version: u32,
    pub path: String,
    pub git_blob_oid: String,
    pub git_object_format: String,
    pub content_sha256: String,
    pub language: Option<String>,
    pub description: Option<String>,
    pub tags: BTreeMap<String, Value>,
    pub symbols: Vec<Value>,
    pub imports: Vec<Value>,
    pub exports: Vec<Value>,
    pub contracts: BTreeMap<String, Value>,
    pub provenance: BTreeMap<String, Value>,
    pub extractor_version: String,
    pub status: String,
    pub extensions: BTreeMap<String, Value>,
    #[serde(flatten)]
    pub unknown: BTreeMap<String, Value>,
}

pub struct Repository {
    root: PathBuf,
    object_format: String,
}

impl Repository {
    pub fn open(directory: impl AsRef<Path>) -> Result<Self, Error> {
        let root = git_output(directory.as_ref(), &["rev-parse", "--show-toplevel"])?;
        let root = PathBuf::from(git_line(&root)?);
        let format = git_output(&root, &["rev-parse", "--show-object-format"])?;
        Ok(Self {
            root,
            object_format: git_line(&format)?.to_owned(),
        })
    }

    pub fn get(&self, path: &str, revision: Revision<'_>) -> Result<Record, Error> {
        validate_path(path)?;
        // Resolve a symbolic ref once so both lookups use the same immutable tree.
        let commit;
        let revision = match revision {
            Revision::Index => Revision::Index,
            Revision::Commit(reference) => {
                commit = self.resolve_commit(reference)?;
                Revision::Commit(&commit)
            }
        };
        let oid = self.entry(path, revision)?.ok_or_else(|| {
            Error::Unavailable(format!(
                "Source file absent from selected revision: {path:?}"
            ))
        })?;
        let metadata = snapshot_path(path);
        let bytes = match revision {
            Revision::Index => {
                if let Some(draft) = self.read_draft(path)? {
                    Some(record_bytes(&draft.record)?)
                } else if self.cache_directory(false)?.is_some() {
                    match self.read_snapshot(&metadata, revision)? {
                        Some(bytes) => Some(bytes),
                        None => self.read_local_snapshot(&metadata)?,
                    }
                } else {
                    match self.read_local_snapshot(&metadata)? {
                        Some(bytes) => Some(bytes),
                        None => self.read_snapshot(&metadata, revision)?,
                    }
                }
            }
            Revision::Commit(_) => self.read_snapshot(&metadata, revision)?,
        };
        let Some(bytes) = bytes else {
            return Ok(Record {
                schema_version: 1,
                path: path.to_owned(),
                content_sha256: self.hash_blob(&oid)?,
                git_blob_oid: oid,
                git_object_format: self.object_format.clone(),
                language: None,
                description: None,
                tags: BTreeMap::new(),
                symbols: Vec::new(),
                imports: Vec::new(),
                exports: Vec::new(),
                contracts: BTreeMap::new(),
                provenance: BTreeMap::new(),
                extractor_version: "none".into(),
                status: "missing".into(),
                extensions: BTreeMap::new(),
                unknown: BTreeMap::new(),
            });
        };
        let mut record: Record = serde_json::from_slice(&bytes)?;
        if record.schema_version != 1
            || record.path != path
            || record.git_object_format != self.object_format
            || !is_hex(&record.content_sha256, 64)
            || !self.valid_oid(&record.git_blob_oid)
        {
            return Err(Error::Conflict(format!("Invalid snapshot for {path:?}")));
        }
        let status =
            if record.git_blob_oid == oid && record.content_sha256 == self.hash_blob(&oid)? {
                "fresh"
            } else {
                "stale"
            };
        record.status = status.into();
        Ok(record)
    }

    pub fn set(&self, path: &str, key: &str, value: Option<Value>) -> Result<(), Error> {
        validate_path(path)?;
        if key.is_empty() || key.chars().any(char::is_control) {
            return Err(Error::Invalid("Invalid tag key".into()));
        }
        let _lock = self.write_lock()?;
        let mut record = self.get(path, Revision::Index)?;
        let provenance_key = format!("tags/{key}");
        if let Some(value) = value {
            record.tags.insert(key.into(), value);
            record
                .provenance
                .insert(provenance_key, serde_json::json!({"source": "manual"}));
        } else if record.tags.remove(key).is_some() {
            record.provenance.remove(&provenance_key);
        } else {
            return Ok(());
        }
        if record.status == "missing" {
            record.status = "fresh".into();
        }
        self.persist_record(&record)
    }

    fn persist_record(&self, record: &Record) -> Result<(), Error> {
        let path = &record.path;
        if self.write_draft(record)? {
            return Ok(());
        }
        let bytes = record_bytes(record)?;
        let directory = self.metadata_directory(true)?;
        let metadata = snapshot_path(path);
        let name = Path::new(&metadata)
            .file_name()
            .expect("generated filename");
        atomic_write(&directory.join(name), &bytes)
    }

    fn write_lock(&self) -> Result<fs::File, Error> {
        let lock_path = self.git(&["rev-parse", "--git-path", "foundry-meta.lock"])?;
        let lock = self.root.join(git_line(&lock_path)?);
        WriteLock::acquire(lock)
    }

    fn resolve_commit(&self, reference: &str) -> Result<String, Error> {
        let object = format!("{reference}^{{commit}}");
        let output = self.git(&["rev-parse", "--verify", "--end-of-options", &object])?;
        Ok(git_line(&output)?.to_owned())
    }

    fn git(&self, args: &[&str]) -> Result<Vec<u8>, Error> {
        git_output(&self.root, args)
    }

    fn valid_oid(&self, oid: &str) -> bool {
        is_hex(oid, self.object_format_len())
    }

    fn object_format_len(&self) -> usize {
        if self.object_format == "sha256" {
            64
        } else {
            40
        }
    }

    fn entry(&self, path: &str, revision: Revision<'_>) -> Result<Option<String>, Error> {
        let raw_path = path_bytes(path)?;
        let output = match (revision, path.starts_with(BYTE_PATH_PREFIX)) {
            (Revision::Index, false) => self.git(&["ls-files", "--stage", "-z", "--", path])?,
            (Revision::Index, true) => self.git(&["ls-files", "--stage", "-z"])?,
            (Revision::Commit(oid), false) => {
                self.git(&["ls-tree", "--full-tree", "-z", oid, "--", path])?
            }
            (Revision::Commit(oid), true) => {
                self.git(&["ls-tree", "--full-tree", "-r", "-z", oid])?
            }
        };
        let mut found = None;
        for entry in output
            .split(|byte| *byte == 0)
            .filter(|entry| !entry.is_empty())
        {
            let tab = entry
                .iter()
                .position(|byte| *byte == b'\t')
                .ok_or_else(|| Error::Unavailable("Invalid Git tree entry".into()))?;
            if entry[tab + 1..] != *raw_path {
                continue;
            }
            let fields: Vec<_> = git_line(&entry[..tab])?.split_ascii_whitespace().collect();
            let oid = match (revision, fields.as_slice()) {
                (Revision::Index, ["100644" | "100755", oid, "0"])
                | (Revision::Commit(_), ["100644" | "100755", "blob", oid]) => oid,
                _ => {
                    return Err(Error::Conflict(format!(
                        "Unsupported or unmerged entry: {path:?}"
                    )));
                }
            };
            if found.is_some() || !self.valid_oid(oid) {
                return Err(Error::Conflict(format!("Invalid Git object for {path:?}")));
            }
            found = Some((*oid).to_owned());
        }
        Ok(found)
    }

    fn hash_blob(&self, oid: &str) -> Result<String, Error> {
        let mut child = git_command(&self.root)
            .args(["cat-file", "blob", oid])
            .stdout(Stdio::piped())
            .spawn()?;
        let mut stdout = child.stdout.take().expect("piped Git stdout");
        let mut hasher = Sha256::new();
        let result = io::copy(&mut stdout, &mut hasher);
        drop(stdout);
        let status = child.wait()?;
        result?;
        if !status.success() {
            return Err(Error::Unavailable(
                "Git could not read the source blob".into(),
            ));
        }
        Ok(format!("{:x}", hasher.finalize()))
    }

    fn read_snapshot(&self, path: &str, revision: Revision<'_>) -> Result<Option<Vec<u8>>, Error> {
        let Some(oid) = self.entry(path, revision)? else {
            return Ok(None);
        };
        let output = self.git(&["cat-file", "-s", &oid])?;
        let size = git_line(&output)?
            .parse()
            .map_err(|_| Error::Unavailable("Git returned an invalid object size".into()))?;
        check_size(size)?;
        Ok(Some(self.git(&["cat-file", "blob", &oid])?))
    }

    fn metadata_directory(&self, create: bool) -> Result<PathBuf, Error> {
        let path = self.root.join(".metadata");
        ensure_directory(&path, create)?;
        Ok(path)
    }

    fn read_local_snapshot(&self, path: &str) -> Result<Option<Vec<u8>>, Error> {
        let directory = match self.metadata_directory(false) {
            Ok(directory) => directory,
            Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let file = directory.join(
            Path::new(path)
                .file_name()
                .expect("generated snapshot filename"),
        );
        read_record_file(&file)
    }
}

fn record_bytes(record: &Record) -> Result<Vec<u8>, Error> {
    let mut bytes = serde_json::to_vec(record)?;
    bytes.push(b'\n');
    check_size(bytes.len() as u64)?;
    Ok(bytes)
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    use io::Write;
    let mut temporary = tempfile::NamedTempFile::new_in(path.parent().expect("record directory"))?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn ensure_directory(path: &Path, create: bool) -> Result<(), Error> {
    if create {
        match fs::create_dir(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    }
    let info = fs::symlink_metadata(path)?;
    if !info.is_dir() || is_link(&info) {
        return Err(Error::Conflict(format!(
            "Unsafe metadata directory: {}",
            path.display()
        )));
    }
    Ok(())
}

fn read_record_file(file: &Path) -> Result<Option<Vec<u8>>, Error> {
    use io::Read;
    match fs::symlink_metadata(file) {
        Ok(info) if info.is_file() && !is_link(&info) => check_size(info.len())?,
        Ok(_) => return Err(Error::Conflict("Unsafe metadata file".into())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    let mut bytes = Vec::new();
    fs::File::open(file)?
        .take(MAX_RECORD_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    check_size(bytes.len() as u64)?;
    Ok(Some(bytes))
}

const BYTE_PATH_PREFIX: &str = "//git-bytes/";

fn canonical_path(raw: &[u8]) -> String {
    if let Ok(text) = std::str::from_utf8(raw)
        && !text.contains('\\')
    {
        return text.to_owned();
    }
    use std::fmt::Write;
    let mut encoded = String::from(BYTE_PATH_PREFIX);
    for byte in raw {
        write!(encoded, "{byte:02x}").expect("writing to String cannot fail");
    }
    encoded
}

fn path_bytes(path: &str) -> Result<std::borrow::Cow<'_, [u8]>, Error> {
    let Some(encoded) = path.strip_prefix(BYTE_PATH_PREFIX) else {
        return Ok(std::borrow::Cow::Borrowed(path.as_bytes()));
    };
    if !encoded.len().is_multiple_of(2) || !encoded.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(Error::Invalid("Invalid byte-encoded Git path".into()));
    }
    let raw: Vec<_> = (0..encoded.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&encoded[index..index + 2], 16).expect("hexadecimal byte"))
        .collect();
    if canonical_path(&raw) != path {
        return Err(Error::Invalid("Noncanonical byte-encoded Git path".into()));
    }
    Ok(std::borrow::Cow::Owned(raw))
}

fn validate_path(path: &str) -> Result<(), Error> {
    let raw = path_bytes(path)?;
    let mut parts = raw.split(|byte| *byte == b'/');
    let first = parts.next().unwrap_or_default();
    if raw.contains(&0)
        || path.contains('\\')
        || first.eq_ignore_ascii_case(b".metadata")
        || std::iter::once(first).chain(parts).any(|part| {
            part.is_empty() || matches!(part, b"." | b"..") || part.eq_ignore_ascii_case(b".git")
        })
    {
        return Err(Error::Invalid(
            "Expected a repository-relative Git file path".into(),
        ));
    }
    Ok(())
}

fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    metadata.file_type().is_symlink()
}

fn check_size(size: u64) -> Result<(), Error> {
    if size > MAX_RECORD_BYTES as u64 {
        return Err(Error::Conflict("Metadata exceeds 256 KiB".into()));
    }
    Ok(())
}

fn is_hex(value: &str, length: usize) -> bool {
    value.len() == length && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn snapshot_path(path: &str) -> String {
    format!(
        ".metadata/{:x}.json",
        Sha256::digest(path_bytes(path).expect("validated Git path"))
    )
}

fn git_line(bytes: &[u8]) -> Result<&str, Error> {
    std::str::from_utf8(bytes)
        .map(|value| {
            value
                .strip_suffix("\r\n")
                .or_else(|| value.strip_suffix('\n'))
                .unwrap_or(value)
        })
        .map_err(|_| Error::Unavailable("Git returned a value outside UTF-8".into()))
}

fn git_command(directory: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .current_dir(directory)
        .env("GIT_LITERAL_PATHSPECS", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_NO_LAZY_FETCH", "1");
    command
}

fn git_output(directory: &Path, args: &[&str]) -> Result<Vec<u8>, Error> {
    let output = git_command(directory).args(args).output()?;
    if !output.status.success() {
        return Err(Error::Unavailable(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ));
    }
    Ok(output.stdout)
}

struct WriteLock;

impl WriteLock {
    fn acquire(path: PathBuf) -> Result<fs::File, Error> {
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        match file.try_lock() {
            Ok(()) => Ok(file),
            Err(fs::TryLockError::WouldBlock) => {
                Err(Error::Conflict("Metadata write lock already held".into()))
            }
            Err(fs::TryLockError::Error(error)) => Err(error.into()),
        }
    }
}
