use super::*;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct LfsPointer<'a> {
    pub digest: &'a str,
    pub size: u64,
}

pub(super) fn lfs_pointer(bytes: &[u8]) -> Option<LfsPointer<'_>> {
    if bytes.len() >= 1024 {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?.strip_suffix('\n')?;
    let mut lines = text.split('\n');
    if !matches!(
        lines.next()?,
        "version https://git-lfs.github.com/spec/v1" | "version https://hawser.github.com/spec/v1"
    ) {
        return None;
    }
    let mut digest = None;
    let mut size = None;
    let mut previous = "";
    for line in lines {
        let (key, value) = line.split_once(' ')?;
        if key <= previous
            || value.is_empty()
            || value.contains('\r')
            || !key.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'-')
            })
        {
            return None;
        }
        previous = key;
        match key {
            "oid" => {
                let hash = value.strip_prefix("sha256:")?;
                if !is_hex(hash, 64) || hash.bytes().any(|byte| byte.is_ascii_uppercase()) {
                    return None;
                }
                digest = Some(hash);
            }
            "size" => {
                if !value.bytes().all(|byte| byte.is_ascii_digit()) {
                    return None;
                }
                size = value.parse().ok();
            }
            _ => {}
        }
    }
    Some(LfsPointer {
        digest: digest?,
        size: size?,
    })
}

impl Repository {
    pub(super) fn matches_lfs_materialization(
        &self,
        oid: &str,
        digest: &str,
        size: u64,
    ) -> Result<bool, Error> {
        let output = self.git(&["cat-file", "-s", oid])?;
        let blob_size = git_line(&output)?
            .parse::<usize>()
            .map_err(|_| Error::Unavailable("Invalid Git blob size".into()))?;
        if blob_size >= 1024 {
            return Ok(false);
        }
        let blob = self.git(&["cat-file", "blob", oid])?;
        Ok(lfs_pointer(&blob)
            .is_some_and(|pointer| pointer.digest == digest && pointer.size == size))
    }
}
