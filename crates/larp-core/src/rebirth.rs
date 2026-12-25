//! Writable state and install policy shared by the core and desktop launcher.
//! Resolving a path is read-only: never create, migrate, or probe old installations.
use std::{
    env, fs, io,
    path::{Component, Path, PathBuf},
};
pub const VERSION: &str = "0.0.1";
pub const ID: &str = "app.otormund.vodkarebirth";

fn rejected(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, why)
}

pub fn root() -> io::Result<PathBuf> {
    let base = if cfg!(windows) {
        env::var_os("LOCALAPPDATA")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    } else {
        env::var_os("XDG_DATA_HOME")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                env::var_os("HOME")
                    .filter(|s| !s.is_empty())
                    .map(|h| PathBuf::from(h).join(".local/share"))
            })
    }
    .ok_or_else(|| rejected("No OS user data folder for Vodka Rebirth"))?;
    let path = base.join(ID);
    check(&path)?;
    Ok(path)
}

/// Refuse redirections even at a parent of an as-yet missing path.
pub fn check(path: &Path) -> io::Result<()> {
    if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        return Err(rejected(
            "Expected an absolute Rebirth path without traversal",
        ));
    }
    for part in path.ancestors() {
        match fs::symlink_metadata(part) {
            Ok(meta) => {
                #[cfg(windows)]
                let link = {
                    use std::os::windows::fs::MetadataExt;
                    meta.file_attributes() & 0x400 != 0
                };
                #[cfg(not(windows))]
                let link = meta.file_type().is_symlink();
                if link {
                    return Err(rejected(
                        "Linked or redirected Rebirth path is not supported",
                    ));
                }
                if part != path && !meta.is_dir() {
                    return Err(rejected("Rebirth parent is not a directory"));
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

pub fn state_path(base: &Path, kind: &str, explicit: Option<&Path>) -> io::Result<PathBuf> {
    if !matches!(kind, "data" | "cache") {
        return Err(rejected("Unknown Rebirth state directory"));
    }
    let expected = base.join(kind);
    if explicit.is_some_and(|p| p != expected) {
        return Err(rejected(
            "Legacy or custom data/cache path refused. Use only the matching Rebirth directory.",
        ));
    }
    check(&expected)?;
    if expected.is_file() {
        return Err(rejected("Rebirth state directory is a file"));
    }
    Ok(expected)
}
pub fn runner(base: &Path) -> io::Result<Option<PathBuf>> {
    let path = base.join("install").join("vodka.exe");
    check(&path)?;
    match fs::metadata(&path) {
        Ok(m) if m.is_file() => Ok(Some(path)),
        Ok(_) => Err(rejected("Rebirth core is not a file")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
