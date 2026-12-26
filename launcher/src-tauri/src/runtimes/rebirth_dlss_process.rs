//! Read-only manual-runner check for the dedicated DLSS transaction. The
//! installation lock is primary; this snapshot is not a process-start lock.
use super::*;
use std::{
    ffi::OsString,
    os::windows::{ffi::OsStringExt, io::{FromRawHandle, OwnedHandle}},
};
use windows::{
    Win32::{
        Foundation::{ERROR_INVALID_PARAMETER, ERROR_NO_MORE_FILES},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
        },
    },
    core::PWSTR,
};

fn selected_running(exe: &Path) -> Result<bool> {
    let expected = same_file::Handle::from_path(exe)?;
    let wanted = exe.file_name().context("Missing Rebirth core name")?;
    // SAFETY: snapshot returns an owned handle, closed by OwnedHandle.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }?;
    let _snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot.0) };
    let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    // SAFETY: initialized structure with the correct size.
    unsafe { Process32FirstW(snapshot, &mut entry) }?;
    loop {
        let end = entry.szExeFile.iter().position(|&ch| ch == 0).unwrap_or(entry.szExeFile.len());
        let name = OsString::from_wide(&entry.szExeFile[..end]);
        if name.eq_ignore_ascii_case(wanted) {
            // Names only narrow the set we inspect. They do not establish the
            // selected install's identity (old VODKA also uses vodka.exe).
            let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, entry.th32ProcessID) };
            match process {
                // The candidate exited since the snapshot. Other inspection
                // failures remain ambiguous and the caller fails closed.
                Err(error) if error.code() == ERROR_INVALID_PARAMETER.to_hresult() => (),
                Err(error) => return Err(error.into()),
                Ok(process) => {
                    let _process = unsafe { OwnedHandle::from_raw_handle(process.0) };
                    let mut path = vec![0u16; 32768];
                    let mut len = path.len() as u32;
                    // SAFETY: valid process handle with query access and a
                    // writable UTF-16 buffer of the advertised size.
                    unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len) }?;
                    let path = PathBuf::from(OsString::from_wide(&path[..len as usize]));
                    if same_file::Handle::from_path(&path)? == expected {
                        return Ok(true);
                    }
                }
            }
        }
        // SAFETY: live snapshot and same initialized PROCESSENTRY32W.
        match unsafe { Process32NextW(snapshot, &mut entry) } {
            Ok(()) => (),
            Err(error) if error.code() == ERROR_NO_MORE_FILES.to_hresult() => return Ok(false),
            Err(error) => return Err(error.into()),
        }
    }
}

pub(super) fn ensure_runner_stopped(exe: &Path) -> Result<()> {
    match selected_running(exe) {
        Ok(false) => Ok(()),
        Ok(true) => bail!("Close the selected Rebirth core before installing DLSS"),
        // Do not expose other process paths or IDs to the webview.
        Err(_) => bail!("Could not verify that the selected Rebirth core is stopped. Close it and try again."),
    }
}
