//! Playtest-only guard on the title's path-based HLE calls. This is not a sandbox:
//! system passthrough, previously opened handles, native libraries, and path races
//! require an actual OS boundary. Never enable by an inherited environment variable.
use super::{PATH_CAP, translate};
use std::{
    ffi::{c_char, c_void},
    fs, io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    sync::OnceLock,
};
use windows_sys::Win32::{
    Foundation::{ERROR_ACCESS_DENIED, SetLastError},
    Globalization::{CP_ACP, MultiByteToWideChar},
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, CREATEFILE2_EXTENDED_PARAMETERS, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_OPEN_REPARSE_POINT, GetFileInformationByHandle,
    },
};

static ROOTS: OnceLock<[PathBuf; 2]> = OnceLock::new();
pub(super) fn active() -> bool {
    ROOTS.get().is_some()
}
fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "Invalid playtest write root",
    )
}

/// Once per process, after the broker has validated and created private Rebirth state folders.
pub fn enable_playtest_write_guard(data: &Path, cache: &Path) -> io::Result<()> {
    let base = data.parent().ok_or_else(invalid)?;
    if base.file_name().and_then(|v| v.to_str()) != Some(larp_core::rebirth::ID)
        || data != base.join("data")
        || cache != base.join("cache")
    {
        return Err(invalid());
    }
    install_guard(data,cache)
}

/// Public launch can use only the independently registered Rebirth-owned
/// roots. Preserve the stricter broker/private-playtest entry above.
pub fn enable_public_state_write_guard(base:&Path,data:&Path,cache:&Path)->io::Result<()> {
    let (data,cache)=larp_core::rebirth::validate_state_pair(base,data,cache,None)?;
    install_guard(&data,&cache)
}

fn install_guard(data:&Path,cache:&Path)->io::Result<()> {
    for p in [data, cache] {
        larp_core::rebirth::check(p)?;
        if !fs::metadata(p)?.is_dir() {
            return Err(invalid());
        }
    }
    fn regular(p: &Path) -> io::Result<PathBuf> {
        let s = p.to_str().ok_or_else(invalid)?;
        let s = s.strip_prefix(r"\\?\").unwrap_or(s);
        if !matches!(s.as_bytes(), [c,b':',b'\\',..] if c.is_ascii_alphabetic()) {
            return Err(invalid());
        }
        Ok(PathBuf::from(s))
    }
    let roots = [regular(data)?, regular(cache)?];
    ROOTS.set(roots).map_err(|_| invalid())
}

fn allowed_component(part: &str) -> bool {
    if part.is_empty()
        || part.ends_with([' ', '.'])
        || part
            .chars()
            .any(|c| c < ' ' || matches!(c, ':' | '<' | '>' | '"' | '|' | '*' | '?'))
    {
        return false;
    }
    let base = part
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    if matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
    ) {
        return false;
    }
    !["COM", "LPT"].iter().any(|p| {
        base.strip_prefix(p).is_some_and(|s| {
            matches!(
                s,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}

fn only_one_link(path: &Path) -> bool {
    let Ok(f) = fs::OpenOptions::new()
        .access_mode(0)
        .share_mode(7)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
    else {
        return false;
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: f is an opened file, info is writable and the API borrows both.
    unsafe {
        GetFileInformationByHandle(f.as_raw_handle(), &mut info) != 0 && info.nNumberOfLinks == 1
    }
}

fn writable(wide: &[u16]) -> bool {
    let Some(roots) = ROOTS.get() else {
        return true;
    };
    let Ok(raw) = String::from_utf16(wide) else {
        return false;
    };
    let raw = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    let bytes = raw.as_bytes();
    if bytes.len() < 4
        || !bytes[0].is_ascii_alphabetic()
        || bytes[0].eq_ignore_ascii_case(&b'G')
        || bytes[1] != b':'
        || !matches!(bytes[2], b'\\' | b'/')
    {
        return false;
    }
    let tail = raw[3..].trim_end_matches(['\\', '/']);
    if !tail.split(['\\', '/']).all(allowed_component) {
        return false;
    }
    let host = if let Some(mapped) = translate(wide) {
        let Ok(host) = String::from_utf16(&mapped[..mapped.len() - 1]) else {
            return false;
        };
        host
    } else {
        raw.to_owned()
    };
    let path = Path::new(host.strip_prefix(r"\\?\").unwrap_or(&host));
    // Exact components, not a string prefix. Fail closed on case/short-name aliases.
    let Some(root) = roots
        .iter()
        .find(|r| path != r.as_path() && path.starts_with(r))
    else {
        return false;
    };
    if path.file_name().is_some_and(|name|name.eq_ignore_ascii_case(larp_core::rebirth::STATE_MARKER)){
        return false;
    }
    if larp_core::rebirth::check(path).is_err() || !root.is_dir() {
        return false;
    }
    match fs::symlink_metadata(path) {
        Ok(m) => m.is_dir() || (m.is_file() && only_one_link(path)),
        Err(e) => e.kind() == io::ErrorKind::NotFound && path.parent().is_some_and(Path::is_dir),
    }
}

fn slice_z<T: Copy + Default + PartialEq>(p: *const T, cap: usize) -> Option<Vec<T>> {
    if p.is_null() {
        return None;
    }
    // SAFETY: the imported function ABI requires readable NUL-terminated path/mode.
    let n = unsafe { (0..cap).take_while(|&i| *p.add(i) != T::default()).count() };
    (n != cap).then(|| unsafe { std::slice::from_raw_parts(p, n) }.to_vec())
}
pub(super) fn deny_w(p: *const u16) -> bool {
    active() && !slice_z(p, PATH_CAP).is_some_and(|s| writable(&s))
}
pub(super) fn deny_a(p: *const c_char) -> bool {
    if !active() {
        return false;
    }
    let Some(s) = slice_z(p.cast::<u8>(), PATH_CAP) else {
        return true;
    };
    let n = s.len() as i32;
    let count = unsafe { MultiByteToWideChar(CP_ACP, 0, s.as_ptr(), n, std::ptr::null_mut(), 0) };
    if count == 0 {
        return true;
    }
    let mut wide = vec![0u16; count as usize];
    let converted =
        unsafe { MultiByteToWideChar(CP_ACP, 0, s.as_ptr(), n, wide.as_mut_ptr(), count) };
    converted != count || !writable(&wide)
}

pub(super) fn reject_win32() {
    unsafe { SetLastError(ERROR_ACCESS_DENIED) };
}
pub(super) fn reject_crt() {
    // Match a failed CRT call, not just Win32 GetLastError.
    let set = super::host!("ucrtbase.dll","_set_errno":extern "C" fn(i32)->i32);
    set(13); // EACCES
    reject_win32();
}
pub(super) fn null_out(out: *mut super::File) {
    if !out.is_null() {
        unsafe {
            *out = std::ptr::null_mut();
        }
    }
}
pub(super) fn mutating_create(access: u32, disp: u32, flags: u32) -> bool {
    // Only known, read/execute-only access plus OPEN_EXISTING is unconditionally safe.
    const READ_ONLY: u32 =
        0x8000_0000 | 0x2000_0000 | 0x0010_0000 | 0x0002_0000 | 0x80 | 0x20 | 0x08 | 0x01;
    disp != 3 || access & !READ_ONLY != 0 || flags & FILE_FLAG_DELETE_ON_CLOSE != 0
}
pub(super) fn create2_flags(params: *const c_void) -> u32 {
    if params.is_null() {
        return 0;
    }
    let p = params.cast::<CREATEFILE2_EXTENDED_PARAMETERS>();
    // Fail closed on unknown structures; read no fields beyond the declared size.
    unsafe {
        if std::ptr::addr_of!((*p).dwSize).read_unaligned() as usize
            != std::mem::size_of::<CREATEFILE2_EXTENDED_PARAMETERS>()
        {
            FILE_FLAG_DELETE_ON_CLOSE
        } else {
            // Conservatively classify delete-on-close even in a malformed field.
            std::ptr::addr_of!((*p).dwFileFlags).read_unaligned()
                | std::ptr::addr_of!((*p).dwFileAttributes).read_unaligned()
                | std::ptr::addr_of!((*p).dwSecurityQosFlags).read_unaligned()
        }
    }
}
fn read_mode(s: &[u8]) -> bool {
    matches!(s, b"r" | b"rb" | b"rt")
}
pub(super) fn mut_mode_a(p: *const c_char) -> bool {
    !slice_z(p.cast::<u8>(), 128).is_some_and(|s| read_mode(&s))
}
pub(super) fn mut_mode_w(p: *const u16) -> bool {
    !slice_z(p, 128)
        .and_then(|s| String::from_utf16(&s).ok())
        .is_some_and(|s| read_mode(s.as_bytes()))
}
pub(super) fn mut_open(flags: i32) -> bool {
    flags & !(0x80 | 0x1000 | 0x2000 | 0x4000 | 0x8000 | 0x10000 | 0x20000 | 0x40000) != 0
}
pub(super) fn mut_fiopen(mode: i32) -> bool {
    mode & 1 == 0 || mode & !(1 | 4 | 0x20 | 0x40) != 0
}
