//! Normal public startup must not adopt a partially installed release.
//! Recovery and private candidate-health verification deliberately do not use
//! this gate: they establish and archive the authenticated terminal receipt.
use anyhow::{Context, Result, ensure};
use std::{fs, path::{Component, Path}};

fn plain_directory_or_absent(path: &Path) -> Result<bool> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error).context("Cannot safely inspect the update recovery path"),
    };
    ensure!(meta.is_dir() && !meta.file_type().is_symlink(), "Unsafe update recovery directory");
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(meta.file_attributes() & 0x400 == 0, "Linked update recovery directory");
    }
    Ok(true)
}

/// Only a safely absent updates/v1/active permits normal startup. Missing
/// parents also mean absence, but links, non-directories and access errors
/// are not absence. Never inspect or adopt the contents of an active slot.
pub(crate) fn refuse_active_update(base: &Path) -> Result<()> {
    ensure!(base.is_absolute() && !base.components().any(|c| c == Component::ParentDir), "Unsafe Rebirth recovery root");
    let ancestors: Vec<_> = base.ancestors().collect();
    for dir in ancestors.into_iter().rev() {
        if !plain_directory_or_absent(dir)? {
            return Ok(());
        }
    }
    let updates = base.join("updates");
    if !plain_directory_or_absent(&updates)? {
        return Ok(());
    }
    let version = updates.join("v1");
    if !plain_directory_or_absent(&version)? {
        return Ok(());
    }
    match fs::symlink_metadata(version.join("active")) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).context("Cannot safely inspect the active update transaction"),
        Ok(_) => anyhow::bail!("An update transaction is still active. Complete or recover it before Play or shader preparation."),
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let exe = std::env::current_exe().unwrap();
            let root = exe.parent().unwrap().join(format!("rebirth-recovery-gate-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            fs::create_dir(&root).unwrap();
            Self(root)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            // Explicit fixture names only; never recurse or follow links.
            for name in ["updates/v1/active","updates/v1","updates"] {
                let path = self.0.join(name);
                if let Ok(meta) = fs::symlink_metadata(&path) {
                    if meta.is_dir() { let _ = fs::remove_dir(&path); }
                    else { let _ = fs::remove_file(&path); }
                }
            }
            let _ = fs::remove_dir(&self.0);
        }
    }

    #[test]
    fn absent_transaction_and_parents_admit_but_every_active_object_refuses() {
        let fixture = Fixture::new();
        let base = &fixture.0;
        assert!(refuse_active_update(base).is_ok());
        fs::create_dir(base.join("updates")).unwrap();
        assert!(refuse_active_update(base).is_ok());
        fs::create_dir(base.join("updates/v1")).unwrap();
        assert!(refuse_active_update(base).is_ok());
        let active = base.join("updates/v1/active");
        fs::create_dir(&active).unwrap();
        assert!(refuse_active_update(base).is_err());
        fs::remove_dir(&active).unwrap();
        fs::write(&active,b"malformed").unwrap();
        assert!(refuse_active_update(base).is_err());
        fs::remove_file(&active).unwrap();
        std::os::windows::fs::symlink_file(base.join("missing"),&active).unwrap();
        assert!(refuse_active_update(base).is_err());
        fs::remove_file(&active).unwrap();
        assert!(refuse_active_update(base).is_ok());
    }

    #[test]
    fn malformed_or_redirected_recovery_parents_refuse() {
        let fixture = Fixture::new();
        let base = &fixture.0;
        let updates = base.join("updates");
        fs::write(&updates,b"not a directory").unwrap();
        assert!(refuse_active_update(base).is_err());
        fs::remove_file(&updates).unwrap();
        std::os::windows::fs::symlink_dir(base.join("missing"),&updates).unwrap();
        assert!(refuse_active_update(base).is_err());
        fs::remove_dir(&updates).unwrap();
        fs::create_dir(&updates).unwrap();
        let v1 = updates.join("v1");
        fs::write(&v1,b"malformed").unwrap();
        assert!(refuse_active_update(base).is_err());
        fs::remove_file(&v1).unwrap();
        std::os::windows::fs::symlink_dir(base.join("missing"),&v1).unwrap();
        assert!(refuse_active_update(base).is_err());
        fs::remove_dir(&v1).unwrap();
    }
}