//! Native clipboard for the already-built, redacted diagnostic report.
//! Tests exercise encoding and ownership without opening the real clipboard.
use anyhow::{Result, ensure};

fn unicode_text(report: &str) -> Result<Vec<u16>> {
    ensure!(!report.is_empty() && report.len() <= super::REPORT_BYTES,
        "Invalid diagnostics report size");
    // CF_UNICODETEXT uses a NUL terminator. Refuse an interior NUL instead
    // of silently copying only a prefix of the redacted report.
    ensure!(!report.contains('\0'), "Diagnostics report contains an unsupported NUL");
    // CF_UNICODETEXT requires CRLF line breaks. Preserve existing CRLF
    // without doubling it; the worst-case expansion is twice the report size.
    let normalized = report.replace("\r\n", "\n").replace('\n', "\r\n");
    Ok(normalized.encode_utf16().chain(Some(0)).collect())
}

/// A movable memory block belongs to us until SetClipboardData succeeds;
/// on any earlier failure release it, on success the OS owns it.
struct Pending<H, F: FnMut(H)> {
    handle: Option<H>,
    free: F,
}
impl<H: Copy, F: FnMut(H)> Pending<H, F> {
    fn new(handle: H, free: F) -> Self { Self { handle: Some(handle), free } }
    fn handle(&self) -> H { self.handle.expect("pending clipboard memory") }
    fn transferred(&mut self) { self.handle = None; }
}
impl<H, F: FnMut(H)> Drop for Pending<H, F> {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() { (self.free)(handle); }
    }
}

#[cfg(windows)]
mod windows_clipboard {
    use super::*;
    use anyhow::Context;
    use std::{thread, time::Duration};
    use windows::Win32::{
        Foundation::{ERROR_SUCCESS, GlobalFree, HANDLE, HWND, SetLastError},
        System::{
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
        },
        UI::WindowsAndMessaging::IsWindow,
    };

    // Standard Windows clipboard format, defined as 13 in Win32.
    const CF_UNICODETEXT: u32 = 13;

    struct Open(bool);
    impl Open {
        fn for_owner(owner: HWND) -> Result<Self> {
            // A clipboard manager may briefly have the clipboard open.
            // Retry on a worker for at most 150 ms, without emptying it first.
            for attempt in 0..=5 {
                // SAFETY: validated, non-null launcher window handle.
                match unsafe { OpenClipboard(Some(owner)) } {
                    Ok(()) => return Ok(Self(true)),
                    Err(e) if attempt == 5 => return Err(e).context("Clipboard is busy or unavailable"),
                    Err(_) => thread::sleep(Duration::from_millis(30)),
                }
            }
            unreachable!()
        }
        fn close(mut self) -> Result<()> {
            // SAFETY: this thread owns a successful OpenClipboard call.
            unsafe { CloseClipboard() }.context("Closing the clipboard")?;
            self.0 = false;
            Ok(())
        }
    }
    impl Drop for Open {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: this guard only exists after successful open.
                let _ = unsafe { CloseClipboard() };
            }
        }
    }

    pub(super) fn write(owner: usize, report: &str) -> Result<()> {
        let owner = HWND(owner as _);
        // SAFETY: user32 validates the window handle; never dereference it.
        ensure!(!owner.0.is_null() && unsafe { IsWindow(Some(owner)) }.as_bool(),
            "Launcher window is not available for clipboard copy");
        let text = unicode_text(report)?;
        let bytes = text.len().checked_mul(size_of::<u16>()).context("Clipboard text size overflow")?;
        // SAFETY: bounded allocation and standard moveable global memory.
        let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes) }.context("Allocating clipboard report")?;
        let mut memory = Pending::new(handle, |handle| {
            // SAFETY: memory remains ours unless clipboard ownership was transferred.
            let _ = unsafe { GlobalFree(Some(handle)) };
        });
        // Complete the allocation/encoding before touching the clipboard.
        // SAFETY: live moveable allocation of exactly the byte size above.
        let target = unsafe { GlobalLock(memory.handle()) }.cast::<u16>();
        ensure!(!target.is_null(), "Could not lock clipboard report memory");
        // SAFETY: lock returned a writable, aligned block large enough for text.
        unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), target, text.len()) };
        // Win32 GlobalUnlock reports zero on the normal last unlock; the
        // generated wrapper yields Err with HRESULT(0). SetLastError clears
        // stale thread errors before invoking it.
        // SAFETY: one lock was acquired immediately above.
        unsafe { SetLastError(ERROR_SUCCESS) };
        match unsafe { GlobalUnlock(memory.handle()) } {
            Err(e) if e.code().0 == 0 => (),
            Err(e) => return Err(e).context("Unlocking clipboard report memory"),
            Ok(()) => anyhow::bail!("Clipboard report memory is still locked"),
        }

        let open = Open::for_owner(owner)?;
        // SAFETY: current thread owns the clipboard, with a non-null window
        // owner; all data is ready to transfer immediately.
        unsafe { EmptyClipboard() }.context("Preparing the clipboard")?;
        unsafe { SetClipboardData(CF_UNICODETEXT, Some(HANDLE(memory.handle().0))) }
            .context("Writing the diagnostics report to the clipboard")?;
        // SetClipboardData succeeded: the OS now owns the HGLOBAL and will
        // free it. Do not free it even if closing the clipboard fails.
        memory.transferred();
        open.close()
    }
}

#[cfg(windows)]
pub(super) fn write(owner: usize, report: &str) -> Result<()> {
    windows_clipboard::write(owner, report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn unicode_report_preserves_text_and_one_terminal_nul() {
        let report = "Driver: Português / 日本語 / \u{1f680}\nRedacted path: <GAME>\n";
        let units = unicode_text(report).unwrap();
        assert_eq!(units.last(), Some(&0));
        assert!(!units[..units.len()-1].contains(&0));
        assert_eq!(String::from_utf16(&units[..units.len()-1]).unwrap(), report.replace('\n', "\r\n"));
        let mixed = unicode_text("one\r\ntwo\nthree").unwrap();
        assert_eq!(String::from_utf16(&mixed[..mixed.len()-1]).unwrap(), "one\r\ntwo\r\nthree");
        assert_eq!(unicode_text(&"\n".repeat(super::super::REPORT_BYTES)).unwrap().len(), 2 * super::super::REPORT_BYTES + 1);
        assert!(unicode_text("x\0hidden").is_err());
        assert!(unicode_text("").is_err());
        assert!(unicode_text(&"x".repeat(super::super::REPORT_BYTES+1)).is_err());
    }

    #[test]
    fn release_occurs_on_failure_but_not_after_clipboard_ownership_transfer() {
        let frees = Cell::new(0);
        {
            let pending = Pending::new(42, |h| { assert_eq!(h, 42); frees.set(frees.get()+1); });
            assert_eq!(pending.handle(), 42);
            // Simulated write failure: scope exits before ownership transfer.
        }
        assert_eq!(frees.get(), 1);
        {
            let mut pending = Pending::new(7, |_| frees.set(frees.get()+1));
            assert_eq!(pending.handle(), 7);
            pending.transferred();
            // Simulated SetClipboardData success, even if later close fails.
        }
        assert_eq!(frees.get(), 1);
    }
}
