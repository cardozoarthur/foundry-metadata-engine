use super::*;
use unicode_normalization::UnicodeNormalization;

impl Repository {
    pub(super) fn path_collisions(
        &self,
        revision: Revision<'_>,
    ) -> Result<Vec<Vec<String>>, Error> {
        let output = match revision {
            Revision::Index => self.git(&["ls-files", "-z"])?,
            Revision::Commit(oid) => {
                self.git(&["ls-tree", "--full-tree", "-r", "--name-only", "-z", oid])?
            }
        };
        let mut groups = BTreeMap::<String, std::collections::BTreeSet<String>>::new();
        for path in output
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty())
        {
            let Ok(path) = std::str::from_utf8(path) else {
                continue;
            };
            if path.starts_with(".metadata/") {
                continue;
            }
            let key: String = path.nfc().flat_map(char::to_uppercase).nfc().collect();
            groups.entry(key).or_default().insert(path.into());
        }
        Ok(groups
            .into_values()
            .filter(|paths| paths.len() > 1)
            .map(|paths| paths.into_iter().collect())
            .collect())
    }

    pub(super) fn projection_conflicts(
        &self,
        revision: Revision<'_>,
    ) -> Result<std::collections::BTreeSet<String>, Error> {
        if cfg!(any(windows, target_os = "macos")) {
            return Ok(self
                .path_collisions(revision)?
                .into_iter()
                .flatten()
                .collect());
        }
        Ok(std::collections::BTreeSet::new())
    }
}
