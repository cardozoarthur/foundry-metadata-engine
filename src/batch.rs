use super::*;
use std::io::{BufRead, BufReader, Read, Seek, Write};

impl Repository {
    /// Stream bounded blob values using one Git process.
    pub(super) fn batch_snapshots(
        &self,
        entries: &[(String, String)],
        mut visit: impl FnMut(&str, &[u8]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        if entries.is_empty() {
            return Ok(());
        }
        let mut requests = tempfile::tempfile()?;
        for (_, oid) in entries {
            if !self.valid_oid(oid) {
                return Err(Error::Conflict("Invalid snapshot object ID".into()));
            }
            writeln!(requests, "{oid}")?;
        }
        requests.rewind()?;
        let mut child = git_command(&self.root)
            .args(["cat-file", "--batch"])
            .stdin(requests)
            .stdout(Stdio::piped())
            .spawn()?;
        let mut stream = BufReader::new(child.stdout.take().expect("piped Git stdout"));
        let result = (|| {
            let mut header = String::new();
            let mut bytes = Vec::new();
            for (path, oid) in entries {
                header.clear();
                stream.by_ref().take(128).read_line(&mut header)?;
                let fields: Vec<_> = header.split_ascii_whitespace().collect();
                let [actual, "blob", size] = fields.as_slice() else {
                    return Err(Error::Unavailable(
                        "Git could not read a metadata object".into(),
                    ));
                };
                if actual != oid {
                    return Err(Error::Conflict("Unexpected Git batch object".into()));
                }
                let size = size
                    .parse::<u64>()
                    .map_err(|_| Error::Unavailable("Invalid Git blob size".into()))?;
                check_size(size)?;
                bytes.resize(size as usize, 0);
                stream.read_exact(&mut bytes)?;
                let mut delimiter = [0];
                stream.read_exact(&mut delimiter)?;
                if delimiter != [b'\n'] {
                    return Err(Error::Unavailable("Invalid Git batch delimiter".into()));
                }
                visit(path, &bytes)?;
            }
            Ok(())
        })();
        drop(stream);
        if result.is_err() {
            let _ = child.kill();
        }
        let exit = child.wait()?;
        result?;
        if !exit.success() {
            return Err(Error::Unavailable("Git batch read failed".into()));
        }
        Ok(())
    }
}
