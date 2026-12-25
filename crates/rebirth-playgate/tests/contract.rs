use contract::*;
use rebirth_playgate as contract;
use std::ffi::OsString;
use std::path::Path;
fn arg(x: &[&str]) -> Vec<OsString> {
    x.iter().map(OsString::from).collect()
}
#[test]
fn exact_operation_only() {
    let path = r"C:\Games\Test";
    assert_eq!(
        title_root(&arg(&["internal-playtest", "--game-dir", path])).unwrap(),
        Path::new(path)
    );
    for a in [
        vec!["run", path, "--execute"],
        vec!["prepare-shaders", path],
        vec!["internal-playtest", path],
        vec!["internal-playtest", "--game-dir", path, "--", "other"],
        vec!["internal-playtest", "--game-dir", r"..\Game"],
        vec!["internal-playtest", "--game-dir", r"\\server\share"],
        vec!["internal-playtest", "--game-dir", r"C:\Games\..\Test"],
        vec!["internal-playtest", "--game-dir", r"C:\Games\Test:1"],
        vec!["internal-playtest", "--game-dir", r"C:\"],
    ] {
        assert!(title_root(&arg(&a)).is_err(), "{a:?}");
    }
}
#[test]
fn ambient_overrides_do_not_pass() {
    for k in [
        "LARP_MFG_UNLOCKER",
        "LARP_STREAMLINE_DIR",
        "LARP_XESS_FG",
        "LARP_DLSS_INT8_FG",
        "LARP_XESS_PATH",
        "VODKA_HOME",
        "__COMPAT_LAYER",
        "COR_ENABLE_PROFILING",
        "MIMALLOC_SHOW_STATS",
        "LARP_GAME_DIR",
        "LARP_DATA_DIR",
        "LARP_CACHE_DIR",
        "LARP_HITCH_MS",
        "LARP_LOG",
        "LARP_LOG_FILE",
        "LARP_CARD_TIMES",
        "LARP_THIN_THREADS",
        "LARP_THIN_CORES",
        "LARP_THIN_PRIORITY",
        "LARP_THIN_CAP_16T_EXTRA",
        "ProgramData",
        "ALLUSERSPROFILE",
        "arbitrary",
    ] {
        assert!(!known_key(k), "{k}");
    }
    for k in [
        "LOCALAPPDATA",
        "APPDATA",
        "TEMP",
        "TMP",
        "SystemRoot",
        "windir",
        "SystemDrive",
        "systemdrive",
        "PATH",
        "USERPROFILE",
        "LARP_NO_MODS",
        "LARP_UPSCALER",
        "LARP_DLSS_PATH",
        "LARP_LOG_HITCH_DETAIL",
        "larp_thin_trace_ms",
        "LARP_THIN_CAP_16T",
        "larp_thin_cap_16t",
    ] {
        assert!(known_key(k), "{k}");
    }
}
