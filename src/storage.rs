use super::*;
use serde_json::json;

/// Optional projection of the authoritative Git record on a local file.
pub trait StorageBackend {
    fn get(&self, file: &Path) -> io::Result<Option<Vec<u8>>>;
    fn set(&self, file: &Path, value: &[u8]) -> io::Result<()>;
    fn remove(&self, file: &Path) -> io::Result<()>;

    fn list(&self, file: &Path) -> io::Result<Vec<&'static str>> {
        Ok(self
            .get(file)?
            .map_or_else(Vec::new, |_| vec!["foundry.meta"]))
    }

    fn probe(&self, directory: &Path) -> io::Result<bool> {
        let temporary = tempfile::NamedTempFile::new_in(directory)?;
        match self.set(temporary.path(), b"foundry") {
            Ok(()) => Ok(self.get(temporary.path())?.as_deref() == Some(b"foundry")),
            Err(error) if error.kind() == io::ErrorKind::Unsupported => Ok(false),
            Err(error) => Err(error),
        }
    }
}

pub struct NativeStorage;

#[cfg(windows)]
mod native {
    use super::*;
    use std::io::{Read, Write};
    use std::os::windows::fs::OpenOptionsExt;

    fn stream(path: &Path) -> PathBuf {
        let mut name = path.as_os_str().to_owned();
        name.push(":foundry.meta:$DATA");
        name.into()
    }

    fn open(path: &Path, write: bool) -> io::Result<fs::File> {
        let info = fs::symlink_metadata(path)?;
        if !info.is_file() || is_link(&info) {
            return Err(io::Error::other("Projection target must be a regular file"));
        }
        fs::OpenOptions::new()
            .read(!write)
            .write(write)
            .create(write)
            .truncate(write)
            .custom_flags(0x00200000) // FILE_FLAG_OPEN_REPARSE_POINT
            .open(stream(path))
    }

    impl StorageBackend for NativeStorage {
        fn get(&self, file: &Path) -> io::Result<Option<Vec<u8>>> {
            match open(file, false) {
                Ok(file) => {
                    let mut bytes = Vec::new();
                    file.take(MAX_RECORD_BYTES as u64 + 1)
                        .read_to_end(&mut bytes)?;
                    if bytes.len() > MAX_RECORD_BYTES {
                        return Err(io::Error::other("Projection exceeds size limit"));
                    }
                    Ok(Some(bytes))
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(error),
            }
        }

        fn set(&self, file: &Path, value: &[u8]) -> io::Result<()> {
            open(file, true)?.write_all(value)
        }

        fn remove(&self, file: &Path) -> io::Result<()> {
            if self.get(file)?.is_some() {
                fs::remove_file(stream(file))?;
            }
            Ok(())
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod native {
    use super::*;
    use std::os::{fd::AsRawFd, unix::fs::OpenOptionsExt};
    const NAME: &std::ffi::CStr = if cfg!(target_os = "macos") {
        c"com.foundry.metadata"
    } else {
        c"user.foundry.meta"
    };

    fn open(path: &Path) -> io::Result<fs::File> {
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        if !file.metadata()?.is_file() {
            return Err(io::Error::other("Projection target must be a regular file"));
        }
        Ok(file)
    }

    fn absent(error: &io::Error) -> bool {
        #[cfg(target_os = "macos")]
        let code = libc::ENOATTR;
        #[cfg(target_os = "linux")]
        let code = libc::ENODATA;
        error.raw_os_error() == Some(code)
    }

    impl StorageBackend for NativeStorage {
        fn get(&self, file: &Path) -> io::Result<Option<Vec<u8>>> {
            let file = open(file)?;
            let mut bytes = vec![0; MAX_RECORD_BYTES];
            let buffer = bytes.as_mut_ptr().cast();
            // The descriptor, C name, and writable buffer live through the syscall.
            #[cfg(target_os = "linux")]
            let count =
                unsafe { libc::fgetxattr(file.as_raw_fd(), NAME.as_ptr(), buffer, bytes.len()) };
            #[cfg(target_os = "macos")]
            let count = unsafe {
                libc::fgetxattr(file.as_raw_fd(), NAME.as_ptr(), buffer, bytes.len(), 0, 0)
            };
            if count < 0 {
                let error = io::Error::last_os_error();
                return if absent(&error) { Ok(None) } else { Err(error) };
            }
            bytes.truncate(count as usize);
            Ok(Some(bytes))
        }

        fn set(&self, file: &Path, value: &[u8]) -> io::Result<()> {
            let file = open(file)?;
            // The descriptor, C name, and readable buffer live through the syscall.
            #[cfg(target_os = "linux")]
            let result = unsafe {
                libc::fsetxattr(
                    file.as_raw_fd(),
                    NAME.as_ptr(),
                    value.as_ptr().cast(),
                    value.len(),
                    0,
                )
            };
            #[cfg(target_os = "macos")]
            let result = unsafe {
                libc::fsetxattr(
                    file.as_raw_fd(),
                    NAME.as_ptr(),
                    value.as_ptr().cast(),
                    value.len(),
                    0,
                    0,
                )
            };
            if result < 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        }

        fn remove(&self, file: &Path) -> io::Result<()> {
            let file = open(file)?;
            // The descriptor and C name live through the syscall.
            #[cfg(target_os = "linux")]
            let result = unsafe { libc::fremovexattr(file.as_raw_fd(), NAME.as_ptr()) };
            #[cfg(target_os = "macos")]
            let result = unsafe { libc::fremovexattr(file.as_raw_fd(), NAME.as_ptr(), 0) };
            if result < 0 {
                let error = io::Error::last_os_error();
                if !absent(&error) {
                    return Err(error);
                }
            }
            Ok(())
        }
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
impl StorageBackend for NativeStorage {
    fn get(&self, _: &Path) -> io::Result<Option<Vec<u8>>> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn set(&self, _: &Path, _: &[u8]) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn remove(&self, _: &Path) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

impl Repository {
    /// Rebuild a discardable native projection for a matching working file.
    pub fn reconcile(&self, path: &str) -> Result<&'static str, Error> {
        let record = self.get(path, Revision::Index)?;
        if self.projection_conflicts(Revision::Index)?.contains(path) {
            return Ok("path-conflict");
        }
        self.project_record(&record)
    }

    pub(super) fn project_record(&self, record: &Record) -> Result<&'static str, Error> {
        let path = &record.path;
        if record.status != "fresh" || path.starts_with(BYTE_PATH_PREFIX) {
            return Ok("skipped");
        }
        let mut file = self.root.clone();
        for part in path.split('/') {
            if part.contains(':') {
                return Ok("skipped");
            }
            file.push(part);
            match fs::symlink_metadata(&file) {
                Ok(info) if !is_link(&info) => {}
                Ok(_) => return Ok("skipped"),
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok("skipped"),
                Err(error) => return Err(error.into()),
            }
        }
        if !file.is_file() {
            return Ok("skipped");
        }
        let mut source = fs::File::open(&file)?;
        let mut hash = Sha256::new();
        let size = io::copy(&mut source, &mut hash)?;
        let working_sha256 = format!("{:x}", hash.finalize());
        if working_sha256 != record.content_sha256
            && !self.matches_lfs_materialization(&record.git_blob_oid, &working_sha256, size)?
        {
            return Ok("skipped");
        }
        let projection = serde_json::to_vec(&json!({
            "schema_version": 1,
            "git_blob_oid": record.git_blob_oid,
            "content_sha256": record.content_sha256,
            "working_sha256": working_sha256
        }))?;
        if NativeStorage.set(&file, &projection).is_err() {
            return Ok("git-fallback");
        }
        Ok("projected")
    }
}
