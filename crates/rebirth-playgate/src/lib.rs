//! Verification of the internal runner's local launch contract. Not an OS sandbox.
use std::{
    ffi::OsString,
    io,
    path::{Component, Path, PathBuf, Prefix},
};
#[cfg(windows)]
mod runtime_paths;
#[cfg(windows)]
mod win;
pub const ID: &str = "app.otormund.vodkarebirth";
pub const RUNNER: &str = "vodka-playtest.exe";
pub const TITLE: &str = "game_scarlett_master.exe";
fn denied(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, reason)
}
pub fn title_root(args: &[OsString]) -> io::Result<PathBuf> {
    if args.len() != 3 || args[0] != "internal-playtest" || args[1] != "--game-dir" {
        return Err(denied(
            "Only internal-playtest --game-dir <absolute local directory> is supported",
        ));
    }
    let path = Path::new(&args[2]);
    let Some(text) = path.to_str() else {
        return Err(denied("Invalid local path"));
    };
    let mut parts = path.components();
    let local = matches!(parts.next(),Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        && matches!(parts.next(), Some(Component::RootDir))
        && matches!(parts.next(), Some(Component::Normal(_)));
    if !local
        || text.contains('/')
        || text[2..].contains(':')
        || text[3..].split('\\').any(|s| {
            s.is_empty()
                || s.ends_with(' ')
                || s.ends_with('.')
                || s.contains(['~', '*', '?', '"', '<', '>', '|'])
                || s.chars().any(char::is_control)
        })
    {
        return Err(denied(
            "Use an absolute local directory without aliases, streams, or traversal",
        ));
    }
    Ok(path.to_owned())
}
const KEYS: [&str; 12] = [
    "LOCALAPPDATA",
    "APPDATA",
    "USERPROFILE",
    "TEMP",
    "TMP",
    "SYSTEMROOT",
    "WINDIR",
    "SYSTEMDRIVE",
    "PATH",
    "LARP_NO_MODS",
    "LARP_UPSCALER",
    "LARP_DLSS_PATH",
];
// The wrapper opts into existing telemetry with this exact pair only.
const FRAME_TIME_DIAGNOSTICS: [(&str, &str); 2] =
    [("LARP_LOG_HITCH_DETAIL", "1"), ("LARP_THIN_TRACE_MS", "10")];

// CPU A/B: allow this opt-in only, not a general worker-count override.
const THIN_CAP_16T: (&str, &str) = ("LARP_THIN_CAP_16T", "1");

pub fn known_key(k: &str) -> bool {
    k.eq_ignore_ascii_case("LARP_RESOLUTION")
        || THIN_CAP_16T.0.eq_ignore_ascii_case(k)
        || FRAME_TIME_DIAGNOSTICS
            .iter()
            .any(|(key, _)| key.eq_ignore_ascii_case(k))
        || KEYS.iter().any(|s| s.eq_ignore_ascii_case(k))
}
pub struct Verified {
    pub title: PathBuf,
    pub data: PathBuf,
    pub cache: PathBuf,
    #[cfg(windows)]
    _session_lock: Option<std::fs::File>,
}
#[cfg(windows)]
pub use win::authorize;
#[cfg(not(windows))]
pub fn authorize(_: &[OsString]) -> io::Result<Verified> {
    Err(denied("Windows required"))
}
