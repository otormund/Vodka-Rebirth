use larp_core::{Config, rebirth};
use std::{env, fs, path::PathBuf, process::Command};

#[test]
fn child_config_probe() {
    let Some(mode) = env::var_os("REBIRTH_FIXTURE_MODE") else {
        return;
    };
    let result = Config::load();
    if mode == "reject" || mode == "log" || mode == "mfg" {
        assert!(result.is_err());
        return;
    }
    let base = PathBuf::from(env::var_os("REBIRTH_FIXTURE_OS_BASE").unwrap()).join(rebirth::ID);
    let cfg = result.unwrap();
    assert_eq!(cfg.data_dir, base.join("data"));
    assert_eq!(cfg.cache_dir, base.join("cache"));
    assert!(!base.exists(), "resolving defaults must not write");
}

#[test]
fn direct_core_does_not_adopt_game_cwd_legacy_dirs_or_environment() {
    let scratch = env::temp_dir().join(format!("rebirth-integration-{}", std::process::id()));
    fs::create_dir(&scratch).unwrap();
    let old = scratch.join("old");
    let appdata = scratch.join("os");
    fs::create_dir_all(old.join("data")).unwrap();
    fs::create_dir(old.join("cache")).unwrap();
    fs::create_dir(&appdata).unwrap();
    fs::write(old.join("data/test-save"), b"old").unwrap();
    let exe = env::current_exe().unwrap();
    for attempt in ["fresh", "reject", "log", "mfg", "mfg-local", "restart"] {
        let mut c = Command::new(&exe);
        c.current_dir(&old)
            .args(["--exact", "child_config_probe", "--nocapture"])
            .env("LOCALAPPDATA", &appdata)
            .env("XDG_DATA_HOME", &appdata)
            .env("REBIRTH_FIXTURE_OS_BASE", &appdata)
            .env("REBIRTH_FIXTURE_MODE", attempt)
            .env("LARP_GAME_DIR", &old)
            .env_remove("LARP_CACHE_DIR")
            .env_remove("LARP_DATA_DIR")
            .env_remove("LARP_LOG_FILE")
            .env_remove("LARP_MFG_UNLOCKER");
        if attempt == "log" {
            c.env("LARP_LOG_FILE", old.join("data/test-save"));
        }
        if attempt == "mfg" {
            c.env("LARP_MFG_UNLOCKER", old.join("plugin.dll"));
        }
        if attempt == "mfg-local" {
            c.env("LARP_MFG_UNLOCKER", appdata.join(rebirth::ID).join("install/mfg/MFGUnlocker.dll"));
        }
        if attempt == "reject" {
            c.env("LARP_DATA_DIR", old.join("data"));
        }
        assert!(c.status().unwrap().success(), "{attempt}");
        assert_eq!(fs::read(old.join("data/test-save")).unwrap(), b"old");
        assert!(!appdata.join(rebirth::ID).exists());
    }
    fs::remove_dir_all(scratch).unwrap();
}

#[cfg(windows)]
#[test]
fn junction_cannot_redirect_new_saves_into_old_data() {
    let tmp = env::temp_dir().join(format!("rebirth-junction-{}", std::process::id()));
    fs::create_dir(&tmp).unwrap();
    let base = tmp.join(rebirth::ID);
    let old = tmp.join("old");
    fs::create_dir_all(&base).unwrap();
    fs::create_dir(&old).unwrap();
    let junction = base.join("data");
    let output=Command::new("powershell.exe").args(["-NoProfile","-NonInteractive","-Command",
      "$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path $env:REBIRTH_TEST_LINK -Target $env:REBIRTH_TEST_TARGET | Out-Null"])
      .env("REBIRTH_TEST_LINK",&junction).env("REBIRTH_TEST_TARGET",&old).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(rebirth::state_path(&base, "data", None).is_err());
    assert!(rebirth::check(&junction.join("nonexistent-slot")).is_err());
    assert_eq!(fs::read_dir(&old).unwrap().count(), 0);
    fs::remove_dir(&junction).unwrap();
    fs::remove_dir_all(tmp).unwrap();
}
