//! Exact handle-relative, single-leaf native Windows operations.
//! Win32 SetFileInformationByHandle's absolute-name form follows a junction
//! substituted after a path check. NtCreateFile and NtSetInformationFile use
//! the already held directory object instead; no absolute-path fallback.
use super::*;
use std::{ffi::{c_void, OsStr}, io, os::windows::{ffi::OsStrExt, io::{AsRawHandle, FromRawHandle}}};
use windows::Win32::{Foundation::HANDLE, Storage::FileSystem::FILE_RENAME_INFO};

pub(super) const OPEN: u32 = 1;
pub(super) const CREATE: u32 = 2;
pub(super) const OPEN_IF: u32 = 3;
const OBJ_CASE_INSENSITIVE: u32 = 0x40;
const OBJ_DONT_REPARSE: u32 = 0x1000;
const FILE_DIRECTORY_FILE: u32 = 1;
const FILE_SYNCHRONOUS_IO_NONALERT: u32 = 0x20;
const FILE_NON_DIRECTORY_FILE: u32 = 0x40;
const FILE_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
const FILE_RENAME_INFORMATION: u32 = 10;

#[repr(C)]
struct UnicodeString { length: u16, maximum_length: u16, buffer: *mut u16 }
#[repr(C)]
struct ObjectAttributes {
    length: u32, root_directory: HANDLE, object_name: *mut UnicodeString,
    attributes: u32, security_descriptor: *mut c_void, security_qos: *mut c_void,
}
#[repr(C)]
struct IoStatusBlock { status_or_pointer: usize, information: usize }

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtCreateFile(handle: *mut HANDLE, access: u32, attributes: *mut ObjectAttributes,
        status: *mut IoStatusBlock, allocation_size: *const i64, file_attributes: u32,
        share_access: u32, disposition: u32, options: u32, ea_buffer: *const c_void, ea_length: u32) -> i32;
    fn NtSetInformationFile(handle: HANDLE, status: *mut IoStatusBlock,
        info: *const c_void, length: u32, class: u32) -> i32;
    fn RtlNtStatusToDosError(status: i32) -> u32;
}
fn status_result(status: i32) -> io::Result<()> {
    if status >= 0 { Ok(()) } else {
        // SAFETY: scalar NTSTATUS -> Win32 error conversion.
        Err(io::Error::from_raw_os_error(unsafe { RtlNtStatusToDosError(status) } as i32))
    }
}

/// A relative NT name must be exactly one unambiguous Windows leaf. No
/// separators, traversal, device/ADS spelling, trailing dots or spaces.
pub(super) fn leaf(name: &OsStr) -> Result<Vec<u16>> {
    let value: Vec<u16> = name.encode_wide().collect();
    ensure!(!value.is_empty() && value.len() <= 255
        && !value.iter().any(|&c| c < 32 || (c < 128 && [b'\\', b'/', b':', b'<', b'>', b'"', b'|', b'?', b'*'].contains(&(c as u8))))
        && !value.last().is_some_and(|&c| c == 46 || c == 32), "Ambiguous paired-update path component");
    let first = name.to_string_lossy().split('.').next().unwrap_or("").to_ascii_uppercase();
    ensure!(!matches!(first.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        && !(["COM","LPT"].iter().any(|prefix| first.strip_prefix(*prefix).is_some_and(|suffix| {
            matches!(suffix, "1"|"2"|"3"|"4"|"5"|"6"|"7"|"8"|"9"|"\u{b9}"|"\u{b2}"|"\u{b3}")
        }))), "Windows device path is not a paired-update member");
    Ok(value)
}

pub(super) fn open(parent: &File, name: &OsStr, access: u32, share: u32, disposition: u32,
    directory: bool) -> Result<io::Result<File>> {
    let mut name = leaf(name)?;
    let length = u16::try_from(name.len() * 2)?;
    // No terminator is required by UNICODE_STRING. The buffer is live for
    // the duration of the synchronous operation and Length is in bytes.
    let mut unicode = UnicodeString { length, maximum_length: length, buffer: name.as_mut_ptr() };
    let mut attrs = ObjectAttributes {
        length: size_of::<ObjectAttributes>() as u32,
        root_directory: HANDLE(parent.as_raw_handle()),
        object_name: &mut unicode, attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
        security_descriptor: std::ptr::null_mut(), security_qos: std::ptr::null_mut(),
    };
    let mut status = IoStatusBlock { status_or_pointer: 0, information: 0 };
    let mut raw = HANDLE::default();
    let options = FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT
        | if directory { FILE_DIRECTORY_FILE } else { FILE_NON_DIRECTORY_FILE };
    // SAFETY: valid held directory HANDLE, live initialized native structs
    // and UTF-16 single leaf; synchronous I/O, no caller-supplied pointers.
    let result = unsafe { NtCreateFile(&mut raw, access, &mut attrs, &mut status, std::ptr::null(),
        FILE_ATTRIBUTE_NORMAL, share, disposition, options, std::ptr::null(), 0) };
    if let Err(error) = status_result(result) { return Ok(Err(error)); }
    ensure!(!raw.is_invalid(), "Native paired-update open returned an invalid handle");
    // SAFETY: NtCreateFile returned an owned, synchronous kernel handle.
    Ok(Ok(unsafe { File::from_raw_handle(raw.0) }))
}

pub(super) fn rename(file: &File, parent: &File, name: &OsStr) -> Result<()> {
    let name = leaf(name)?;
    let name_bytes = name.len().checked_mul(2).context("Paired-update name too long")?;
    let offset = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
    let bytes = (offset + name_bytes + 2).max(size_of::<FILE_RENAME_INFO>());
    let mut storage = vec![0usize; bytes.div_ceil(size_of::<usize>())];
    let header = storage.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    let mut status = IoStatusBlock { status_or_pointer: 0, information: 0 };
    // SAFETY: FILE_RENAME_INFORMATION/FILE_RENAME_INFO on Windows share
    // the native layout (one flags/BOOLEAN union, pointer, byte count, name).
    // Zero flags mean no replace. RootDirectory is the exact pinned parent,
    // and the buffer includes only one validated relative leaf.
    let result = unsafe {
        (*header).RootDirectory = HANDLE(parent.as_raw_handle());
        (*header).FileNameLength = u32::try_from(name_bytes)?;
        std::ptr::copy_nonoverlapping(name.as_ptr(),
            storage.as_mut_ptr().cast::<u8>().add(offset).cast::<u16>(), name.len());
        NtSetInformationFile(HANDLE(file.as_raw_handle()), &mut status,
            storage.as_ptr().cast(), u32::try_from(bytes)?, FILE_RENAME_INFORMATION)
    };
    status_result(result).context("Handle-relative no-replace rename failed")
}
