// This process-only fixture never touches the actual game or existing save directories.
#[cfg(test)]
#[test]
fn playtest_limits_mutations() {
    use std::{ffi::CString, fs, time::SystemTime};
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, GetLastError, INVALID_HANDLE_VALUE,
    };
    if std::env::var_os("REBIRTH_HLE_TEST_CHILD").is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "modules::files::playtest_limits_mutations",
                "--nocapture",
            ])
            .env("REBIRTH_HLE_TEST_CHILD", "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let root = std::env::temp_dir().join(format!(
        "rebirth-hle-test-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    struct Clean(std::path::PathBuf);
    impl Drop for Clean {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Clean(root.clone());
    let game = root.join("synthetic-title");
    let base = root.join(larp_core::rebirth::ID);
    let data = base.join("data");
    let cache = base.join("cache");
    for dir in [&game, &data, &cache] {
        fs::create_dir_all(dir).unwrap();
    }
    let outside = game.join("sentinel");
    fs::write(&outside, b"untouched").unwrap();
    mount_at('G', &game);
    mount_at('T', &data);
    enable_playtest_write_guard(&data, &cache).unwrap();
    fn wz(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }
    let w = wz(r"G:\sentinel");
    let handle = |path: *const u16, access, disposition, flags| {
        CreateFileW(
            path,
            access,
            7,
            std::ptr::null(),
            disposition,
            flags,
            std::ptr::null_mut(),
        )
    };
    let h = handle(w.as_ptr(), 0x8000_0000, 3, 0);
    assert_ne!(h, INVALID_HANDLE_VALUE);
    unsafe {
        CloseHandle(h);
    }
    for (access, disposition, flags) in [
        (0x4000_0000, 3, 0),
        (0, 4, 0),
        (0, 3, 0x0400_0000),
        (0x0200_0000, 3, 0),
    ] {
        let h = handle(w.as_ptr(), access, disposition, flags);
        if h != INVALID_HANDLE_VALUE {
            unsafe {
                CloseHandle(h);
            }
        }
        assert_eq!(h, INVALID_HANDLE_VALUE, "protected write allowed");
        assert_eq!(unsafe { GetLastError() }, ERROR_ACCESS_DENIED);
    }
    let t = wz(r"T:\private");
    let h = handle(t.as_ptr(), 0x4000_0000, 2, 0);
    assert_ne!(h, INVALID_HANDLE_VALUE, "fixture state write");
    unsafe {
        CloseHandle(h);
    }
    assert!(data.join("private").exists());
    assert_eq!(MoveFileExW(t.as_ptr(), w.as_ptr(), 1), 0);
    assert_eq!(MoveFileExW(w.as_ptr(), t.as_ptr(), 1), 0);
    assert_eq!(DeleteFileW(wz(outside.to_str().unwrap()).as_ptr()), 0);
    assert_eq!(DeleteFileA(c"G:\\sentinel".as_ptr()), 0);
    for mode in ["w", "a", "r+", "rbD"] {
        let mode = CString::new(mode).unwrap();
        assert!(fopen(c"G:\\sentinel".as_ptr(), mode.as_ptr()).is_null());
    }
    assert_eq!(_wopen(w.as_ptr(), 0x40, 0), -1);
    assert_eq!(fiopen_wide(w.as_ptr(), 2, 0).is_null(), true);
    assert_eq!(SetFileAttributesW(w.as_ptr(), 1), 0);
    assert_eq!(
        CreateDirectoryW(wz(r"G:\new").as_ptr(), std::ptr::null()),
        0
    );
    fs::hard_link(&outside, data.join("multi")).unwrap();
    let h = handle(wz(r"T:\multi").as_ptr(), 0x4000_0000, 3, 0);
    if h != INVALID_HANDLE_VALUE {
        unsafe {
            CloseHandle(h);
        }
    }
    assert_eq!(h, INVALID_HANDLE_VALUE);
    assert_eq!(
        CreateFile2(w.as_ptr(), 0x4000_0000, 7, 3, std::ptr::null()),
        INVALID_HANDLE_VALUE
    );
    use windows_sys::Win32::Storage::FileSystem::CREATEFILE2_EXTENDED_PARAMETERS;
    let mut params = CREATEFILE2_EXTENDED_PARAMETERS::default();
    params.dwSize = std::mem::size_of::<CREATEFILE2_EXTENDED_PARAMETERS>() as u32;
    params.dwFileFlags = 0x0400_0000;
    assert_eq!(
        CreateFile2(w.as_ptr(), 0, 7, 3, (&raw const params).cast()),
        INVALID_HANDLE_VALUE
    );
    params.dwFileFlags = 0;
    params.dwFileAttributes = 0x0400_0000;
    assert_eq!(
        CreateFile2(w.as_ptr(), 0, 7, 3, (&raw const params).cast()),
        INVALID_HANDLE_VALUE
    );
    assert_eq!(unsafe { GetLastError() }, ERROR_ACCESS_DENIED);
    let mut out = std::ptr::dangling_mut();
    assert_eq!(
        fopen_s(&mut out, c"G:\\sentinel".as_ptr(), c"a".as_ptr()),
        13
    );
    assert!(out.is_null());
    assert_eq!(_wutime64(w.as_ptr(), std::ptr::null_mut()), -1);
    assert_eq!(_wchmod(w.as_ptr(), 0x100), -1);
    assert_eq!(remove(c"G:\\sentinel".as_ptr()), -1);
    assert_eq!(fiopen(c"G:\\sentinel".as_ptr(), 2, 0), std::ptr::null_mut());
    assert_eq!(RemoveDirectoryW(wz(r"G:\").as_ptr()), 0);
    assert_eq!(SetCurrentDirectoryA(c"G:\\".as_ptr()), 0);
    for invalid in [
        r"..\sentinel",
        r"T:\..\escape",
        r"T:\private:outside",
        r"T:\NUL",
        r"\\.\C:\notreal",
        r"T:\private.",
    ] {
        assert_eq!(
            handle(wz(invalid).as_ptr(), 0x4000_0000, 4, 0),
            INVALID_HANDLE_VALUE
        );
        assert_eq!(unsafe { GetLastError() }, ERROR_ACCESS_DENIED);
    }
    let cache_file = cache.join("derived");
    fs::write(&cache_file, b"x").unwrap();
    assert_ne!(DeleteFileW(wz(cache_file.to_str().unwrap()).as_ptr()), 0);
    assert!(!cache_file.exists());
    assert_eq!(fs::read(outside).unwrap(), b"untouched");
}
