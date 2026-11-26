use super::*;

const SYNC_HOOK: &str = "#!/bin/sh\n# foundry-meta managed hook v1\nexec foundry-meta sync\n";

const CHECK_HOOK: &str =
    "#!/bin/sh\n# foundry-meta managed hook v1\nexec foundry-meta check-push\n";
const HYDRATE_HOOK: &str =
    "#!/bin/sh\n# foundry-meta managed hook v1\nexec foundry-meta hydrate >/dev/null\n";

const HOOKS: &[(&str, &str)] = &[
    ("pre-commit", SYNC_HOOK),
    ("pre-push", CHECK_HOOK),
    ("post-commit", HYDRATE_HOOK),
    ("post-checkout", HYDRATE_HOOK),
    ("post-merge", HYDRATE_HOOK),
    ("post-rewrite", HYDRATE_HOOK),
];
impl Repository {
    pub fn manage_hooks(&self, install: bool) -> Result<usize, Error> {
        let _lock = self.write_lock()?;
        let mut plan = Vec::new();
        for &(name, script) in HOOKS {
            let path = self.hook_path(name)?;
            let current = read_record_file(&path)?;
            if current
                .as_deref()
                .is_some_and(|bytes| bytes != script.as_bytes())
            {
                if install {
                    return Err(Error::Conflict(format!(
                        "Existing {name} hook owns its path; configure foundry-meta in the existing hook"
                    )));
                }
                continue;
            }
            if current.is_none() == install {
                plan.push((path, script));
            }
        }
        for (path, script) in &plan {
            if install {
                Self::install_script(path, script)?;
            } else if read_record_file(path)?.as_deref() == Some(script.as_bytes()) {
                fs::remove_file(path)?;
            }
        }
        Ok(plan.len())
    }

    pub fn install_hook(&self) -> Result<bool, Error> {
        let path = self.hook_path("pre-commit")?;
        let directory = path.parent().expect("hook directory");
        ensure_directory(directory, true)?;
        if let Some(bytes) = read_record_file(&path)? {
            if bytes == SYNC_HOOK.as_bytes() {
                return Ok(false);
            }
            return Err(Error::Conflict(
                "An existing pre-commit hook owns this path; add foundry-meta sync to it".into(),
            ));
        }
        Self::install_script(&path, SYNC_HOOK)?;
        Ok(true)
    }

    fn install_script(path: &Path, script: &str) -> Result<(), Error> {
        let directory = path.parent().expect("hook directory");
        ensure_directory(directory, true)?;
        use io::Write;
        let mut pending = tempfile::NamedTempFile::new_in(directory)?;
        pending.write_all(script.as_bytes())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            pending
                .as_file()
                .set_permissions(fs::Permissions::from_mode(0o755))?;
        }
        pending.as_file().sync_all()?;
        pending
            .persist_noclobber(path)
            .map_err(|error| error.error)?;
        Ok(())
    }

    pub fn uninstall_hook(&self) -> Result<bool, Error> {
        let path = self.hook_path("pre-commit")?;
        let Some(bytes) = read_record_file(&path)? else {
            return Ok(false);
        };
        if bytes != SYNC_HOOK.as_bytes() {
            return Err(Error::Conflict(
                "The pre-commit hook does not match this installation".into(),
            ));
        }
        fs::remove_file(path)?;
        Ok(true)
    }

    fn hook_path(&self, name: &str) -> Result<PathBuf, Error> {
        let config = git_command(&self.root)
            .args(["config", "--show-origin", "--get", "core.hooksPath"])
            .output()?;
        match config.status.code() {
            Some(0) => {
                return Err(Error::Conflict(
                    "core.hooksPath is configured; add foundry-meta sync to the existing manager"
                        .into(),
                ));
            }
            Some(1) => {}
            _ => return Err(Error::Unavailable("Unable to check core.hooksPath".into())),
        }
        let path = self.git(&["rev-parse", "--git-path", &format!("hooks/{name}")])?;
        Ok(self.root.join(git_line(&path)?))
    }
}
