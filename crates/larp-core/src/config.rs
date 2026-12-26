//! Where the user's files live: each from its environment variable, else
//! the default.

use crate::rebirth;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::policy::ensure_outside_repo;

#[derive(Debug, Default, Clone)]
pub struct Config {
    /// The user's dump of the title (`LARP_GAME_DIR`).
    pub game_dir: Option<PathBuf>,
    /// Root for all derived data (`LARP_CACHE_DIR`). Always outside the
    /// repository.
    pub cache_dir: PathBuf,
    /// What titles write and must keep, persistent local storage
    /// (`LARP_DATA_DIR`). Never inside the cache, which may be deleted at
    /// any time.
    pub data_dir: PathBuf,
}

impl Config {
    /// Loads configuration from the environment.
    pub fn load() -> Result<Self> {
        let env_path = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
        let base = rebirth::root()?;
        anyhow::ensure!(env_path("LARP_LOG_FILE").is_none(), "LARP_LOG_FILE redirection is disabled in the Rebirth foundation");
        check_mfg_path(&base, env_path("LARP_MFG_UNLOCKER").as_deref())?;
        let game_dir=env_path("LARP_GAME_DIR");
        let data=env_path("LARP_DATA_DIR").unwrap_or_else(||base.join("data"));
        let cache=env_path("LARP_CACHE_DIR").unwrap_or_else(||base.join("cache"));
        let (data_dir,cache_dir)=rebirth::validate_state_pair(&base,&data,&cache,game_dir.as_deref())?;
        Ok(Config { game_dir, cache_dir, data_dir })
    }

    /// Returns `<cache>/<sub>`, creating it, after checking that it is outside the source tree.
    pub fn cache_subdir(&self, sub: &str) -> Result<PathBuf> {
        subdir(&self.cache_dir, sub)
    }

    /// Returns `<data>/<sub>`, creating it, after checking that it is outside the source tree.
    pub fn data_subdir(&self, sub: &str) -> Result<PathBuf> {
        subdir(&self.data_dir, sub)
    }
}

// The regular launcher may select its installed MFG runtime. Actual package
// bytes, hardware and Play-only authorization are checked by public_launch;
// this early configuration read only rejects external path overrides.
fn check_mfg_path(base: &Path, selected: Option<&Path>) -> Result<()> {
    if let Some(path) = selected {
        let expected = base.join("install").join("mfg").join("MFGUnlocker.dll");
        anyhow::ensure!(path == expected, "MFG-Unlocker must use the local Rebirth runtime folder");
        rebirth::check(path)?;
    }
    Ok(())
}
fn subdir(root: &Path, sub: &str) -> Result<PathBuf> {
    anyhow::ensure!(Path::new(sub).components().all(|c| matches!(c, std::path::Component::Normal(_))), "Expected a relative Rebirth subdirectory");
    let dir = root.join(sub);
    rebirth::check(&dir)?;
    ensure_outside_repo(&dir)?;
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    Ok(dir)
}
