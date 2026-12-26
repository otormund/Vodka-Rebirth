//! Private, fail-closed Windows candidate health lane. This does not register
//! an updater IPC or install anything. Only the independently authenticated
//! bootstrap parent may launch it with the two private inherited pipes.
use super::{health_wire, signed::*, signed_helper, *};
use health_wire::{Binding, HealthSession};
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    ffi::OsStr,
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::{AsRawHandle, FromRawHandle, OwnedHandle}},
    sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}},
};
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder, webview::NewWindowResponse};
use windows::{
    core::PWSTR,
    Win32::{
        Foundation::{GetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAG_PROTECT_FROM_CLOSE,
            HANDLE_FLAGS, SetHandleInformation, WAIT_TIMEOUT},
        Storage::FileSystem::{FILE_TYPE_PIPE, GetFileType},
        System::{
            Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS},
            Threading::{GetProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject},
        },
    },
};

const PLAN_LIMIT: u64 = 4 * 1024 * 1024;
const HEALTH_COMMAND: &str = "rebirth_health_ready";
const FRONTEND_MARKER: &str = "__REBIRTH_HEALTH_ONLY__";
const FRONTEND_TIMEOUT: Duration = Duration::from_secs(25);

fn hex_text(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn release_gate(debug: bool, dev: bool, key: impl FnOnce() -> Result<[u8;32]>) -> Result<[u8;32]> {
    ensure!(!debug && !dev, "Private update health requires an embedded release build");
    key()
}

fn admission<'a>(args: impl IntoIterator<Item = &'a OsStr>, read: Option<&OsStr>, write: Option<&OsStr>) -> Result<Option<(usize, usize)>> {
    let read = read.map(|value| value.to_str().context("Invalid health request pipe marker")).transpose()?;
    let write = write.map(|value| value.to_str().context("Invalid health ACK pipe marker")).transpose()?;
    health_wire::requested_with_handles(args, read, write).map_err(anyhow::Error::msg)
}

// Return None only if this is an ordinary launch with no private marker.
// Any malformed switch/pipe admission returns Some(Err) and exits before the
// ordinary Tauri builder. The context factory is lazy and only called after
// authentication.
pub(crate) fn run_health_requested(context: fn() -> tauri::Context<tauri::Wry>) -> Option<Result<()>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let read = std::env::var_os(health_wire::REQUEST_HANDLE_ENV);
    let write = std::env::var_os(health_wire::ACK_HANDLE_ENV);
    match admission(args.iter().map(|a| a.as_os_str()), read.as_deref(), write.as_deref()) {
        Ok(None) => None,
        Ok(Some((read, write))) => Some(run(read, write, context)),
        Err(error) => Some(Err(error)),
    }
}

// Only after a trusted parent and configured release pin have been verified
// may the child claim these inherited handles. Never inherit them into WebView.
fn take_pipes(read: usize, write: usize) -> Result<(File, File)> {
    ensure!(read != write && read != 0 && write != 0, "Invalid private health pipe identities");
    let handles = [HANDLE(read as _), HANDLE(write as _)];
    for handle in handles {
        let mut flags = 0u32;
        // SAFETY: these Win32 queries validate the incoming handle without
        // claiming ownership or dereferencing an address supplied by argv/env.
        unsafe {
            ensure!(GetFileType(handle) == FILE_TYPE_PIPE, "Inherited health endpoint is not a pipe");
            GetHandleInformation(handle, &mut flags)?;
        }
        ensure!(flags & HANDLE_FLAG_INHERIT.0 != 0 && flags & HANDLE_FLAG_PROTECT_FROM_CLOSE.0 == 0,
            "Invalid inherited health pipe flags");
    }
    for handle in handles {
        // SAFETY: both distinct live pipe handles were validated above.
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0))?; }
    }
    // SAFETY: private startup occurs before ordinary launcher IO; the trusted
    // worker passed these distinct inheritable pipe handles for our ownership.
    // The worker closes its child-side duplicates; no WebView child inherits.
    Ok(unsafe { (File::from_raw_handle(handles[0].0), File::from_raw_handle(handles[1].0)) })
}

fn same_path(a: &Path, b: &Path) -> bool {
    // Windows path component comparisons normalize both slash styles.
    let mut a = a.components();
    let mut b = b.components();
    loop {
        match (a.next(), b.next()) {
            (Some(x), Some(y)) if x.as_os_str().eq_ignore_ascii_case(y.as_os_str()) => (),
            (None, None) => return true,
            _ => return false,
        }
    }
}

fn parent_pid(child: u32) -> Result<u32> {
    // SAFETY: Win32 returns a fresh snapshot handle owned by us.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?.0) };
    let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    let raw = HANDLE(snapshot.as_raw_handle());
    // SAFETY: snapshot and initialized writable PROCESSENTRY32W.
    unsafe { Process32FirstW(raw, &mut entry)?; }
    loop {
        if entry.th32ProcessID == child {
            ensure!(entry.th32ParentProcessID != 0 && entry.th32ParentProcessID != child, "Missing private health parent");
            return Ok(entry.th32ParentProcessID);
        }
        // SAFETY: same snapshot and initialized writable entry.
        unsafe { Process32NextW(raw, &mut entry)?; }
    }
}

struct Worker {
    pid: u32,
    handle: OwnedHandle,
    _helper: signed_helper::PinnedHelper,
}
impl Worker {
    fn live(&self) -> Result<()> {
        let process = HANDLE(self.handle.as_raw_handle());
        // SAFETY: exact retained PROCESS handle, nonblocking wait.
        ensure!(unsafe { GetProcessId(process) } == self.pid
            && unsafe { WaitForSingleObject(process, 0) } == WAIT_TIMEOUT, "Private health worker is no longer alive");
        Ok(())
    }
}

fn worker_for(base: &Path, own_pid: u32) -> Result<Worker> {
    let helper = signed_helper::verify_installed_helper(base)?;
    let pid = parent_pid(own_pid)?;
    // SAFETY: fresh handle to query actual parent identity and liveness only.
    let handle = unsafe { OwnedHandle::from_raw_handle(OpenProcess(
        PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, pid)?.0) };
    let mut path = [0u16; 32768];
    let mut len = path.len() as u32;
    // SAFETY: live query handle and initialized writable UTF-16 buffer.
    unsafe { QueryFullProcessImageNameW(HANDLE(handle.as_raw_handle()), PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len)?; }
    ensure!(len > 0 && (len as usize) < path.len(), "Cannot resolve private health worker image");
    let actual = PathBuf::from(std::ffi::OsString::from_wide(&path[..len as usize]));
    crate::rebirth::check(&actual)?;
    ensure!(same_path(&actual, helper.path())
        && same_file::is_same_file(&actual, helper.path())?, "Health parent is not the fixed signed Rebirth helper");
    let worker = Worker { pid, handle, _helper: helper };
    worker.live()?;
    Ok(worker)
}

// Leases are a cooperative exclusion check, not authentication. Authentication
// comes from the signed fixed parent and the private PID-bound challenge.
fn check_worker_leases(base: &Path) -> Result<()> {
    for path in [
        base.join("install/.vodka-install.lock"),
        base.join("updates/v1/update.lock"),
        base.join("instance/running.lock"),
    ] {
        crate::rebirth::check(&path)?;
        let open = File::options().read(true).share_mode(7).custom_flags(0x0020_0000).open(&path);
        ensure!(open.is_err_and(|error| error.raw_os_error() == Some(32)),
            "Private health requires the worker's active installation, update and session leases");
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanProjection {
    schema: u32,
    txid: String,
    selection: SelectionProjection,
    #[serde(rename = "entries")]
    _entries: serde::de::IgnoredAny,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SelectionProjection {
    #[serde(rename = "previous")]
    _previous: serde::de::IgnoredAny,
    candidate: ReceiptProjection,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReceiptProjection { tag: String, digest: String, zip_size: u64 }

struct PendingPair { digest: [u8; 32], _pins: Vec<File> }

fn verify_pending_at(base: &Path, own_exe: &Path, key: &[u8; 32], tag: &str, build: &str, binding: &Binding) -> Result<PendingPair> {
    let install = base.join("install");
    let expected = install.join(LAUNCHER_NAME);
    crate::rebirth::check(own_exe)?;
    ensure!(same_path(own_exe, &expected) && same_file::is_same_file(own_exe, &expected)?,
        "Private health requires the exact paired candidate executable");
    crate::rebirth::check(&install)?;
    let active = base.join("updates/v1/active");
    let (plan_raw, plan_pin) = read_pinned_member(&active.join("plan.json"), PLAN_LIMIT)?;
    let plan: PlanProjection = serde_json::from_slice(&plan_raw).context("Invalid pending health transaction plan")?;
    ensure!(plan.schema == 1 && plan.txid == hex_text(binding.txid())
        && plan.selection.candidate.tag == tag
        && plan.selection.candidate.digest == hex_text(binding.manifest_digest()),
        "Pending health plan differs from the exact worker challenge");
    let (raw, raw_pin) = read_pinned_member(&active.join("new.json"), MANIFEST_LIMIT)?;
    let (sig, sig_pin) = read_pinned_member(&active.join("new.sig"), SIGNATURE_LEN)?;
    let manifest = verify_manifest(&raw, &sig, key, tag, plan.selection.candidate.zip_size)?;
    let digest: [u8; 32] = Sha256::digest(&raw).into();
    ensure!(&digest == binding.manifest_digest() && manifest.digest() == plan.selection.candidate.digest,
        "Authenticated pending release differs from the worker challenge");
    ensure!(manifest.matches_source_shader_inventory(), "Pending candidate shader inventory differs from this release");
    let mut pins = manifest.verify_installed_members(&install, build)?;
    pins.extend([plan_pin, raw_pin, sig_pin]);
    Ok(PendingPair { digest, _pins: pins })
}

fn webview_path(base: &Path, binding: &Binding) -> PathBuf {
    base.join("updates/v1/active").join(format!("health-webview-{}", hex_text(binding.txid())))
}

fn frontend_message(payload: &serde_json::Value) -> Result<(u32, &str)> {
    let map = payload.as_object().context("Invalid private health IPC payload")?;
    ensure!(map.len() == 2 && map.contains_key("protocol") && map.contains_key("proof"), "Unexpected private health IPC fields");
    let protocol = u32::try_from(map.get("protocol").and_then(|x| x.as_u64()).context("Missing health protocol")?)?;
    let proof = map.get("proof").and_then(|x| x.as_str()).context("Missing frontend health proof")?;
    Ok((protocol, proof))
}

// Consume the sole writable endpoint before inspecting every invocation, even
// when URL resolution or the body itself is invalid. Dropping it is EOF without ACK.
fn claim_frontend<'a>(slot: &mut Option<File>, command: &str, url: Result<tauri::Url>,
    payload: &'a tauri::ipc::InvokeBody) -> Result<(File, tauri::Url, u32, &'a str)> {
    let ack = slot.take().context("Private health ACK already attempted")?;
    ensure!(command == HEALTH_COMMAND, "Unexpected private health IPC command");
    let url = url?;
    let tauri::ipc::InvokeBody::Json(payload) = payload else {
        bail!("Private health IPC requires an exact JSON proof");
    };
    let (protocol, proof) = frontend_message(payload)?;
    Ok((ack,url,protocol,proof))
}

// Active only in the private Tauri builder. No Launcher state is managed.
struct Bridge {
    session: HealthSession,
    ack: Option<File>,
    worker: Worker,
    _pair: PendingPair,
}
impl Bridge {
    fn complete(&mut self, window: &str, url: Result<tauri::Url>, command: &str, payload: &tauri::ipc::InvokeBody) -> Result<()> {
        let (mut ack,url,protocol,proof) = claim_frontend(&mut self.ack,command,url,payload)?;
        self.worker.live()?;
        let frame = self.session.complete(window, url.as_str(), protocol, proof).map_err(anyhow::Error::msg)?;
        ack.write_all(&frame).context("Cannot deliver private health ACK")?;
        drop(ack); // worker expects exactly one frame followed by EOF
        Ok(())
    }
}

fn run(read: usize, write: usize, context: fn() -> tauri::Context<tauri::Wry>) -> Result<()> {
    let key = release_gate(cfg!(debug_assertions), tauri::is_dev(), pinned_key)?;
    let base = crate::process::public_launch::actual_base()?;
    ensure!(crate::platform::fixed_drive(&base) && base == crate::rebirth::root()?, "Private health requires the actual Windows user's Rebirth root on a fixed local drive");
    let own_pid = std::process::id();
    let worker = worker_for(&base, own_pid)?;
    check_worker_leases(&base)?;
    let (request, ack) = take_pipes(read, write)?;
    let binding = Binding::read_request(request).map_err(anyhow::Error::msg)?;
    ensure!(binding.child_pid() == own_pid && binding.worker_pid() == worker.pid, "Wrong private health process binding");
    let pair = verify_pending_at(&base, &std::env::current_exe()?, &key,
        concat!("v", env!("CARGO_PKG_VERSION")), env!("VODKA_BUILD_ID"), &binding)?;
    let directory = webview_path(&base, &binding);
    let mut token = [0u8; 16];
    SystemRandom::new().fill(&mut token).map_err(|_| anyhow!("Cannot generate frontend health proof"))?;
    let proof = hex_text(&token);
    let session = HealthSession::new(binding, own_pid, worker.pid, &pair.digest, &proof).map_err(anyhow::Error::msg)?;
    let marker = serde_json::json!({"protocol":health_wire::PROTOCOL,"proof":proof});
    let script = format!("Object.defineProperty(globalThis,{FRONTEND_MARKER:?},{{value:Object.freeze({marker}),writable:false,configurable:false}});");
    worker.live()?;
    // The only new writable path is the exact transaction-owned WebView folder,
    // created after all identities and signed candidate bytes have verified.
    crate::rebirth::check(&directory)?;
    fs::create_dir(&directory).context("Cannot create private health WebView directory")?;
    crate::rebirth::check(&directory)?;

    let bridge = Arc::new(Mutex::new(Bridge { session, ack: Some(ack), worker, _pair: pair }));
    let acknowledged = Arc::new(AtomicBool::new(false));
    let watchdog = acknowledged.clone();
    let watchdog_bridge = bridge.clone();
    let proof_result = acknowledged.clone();
    let context = context(); // embedded assets only; release gate ran first
    let app = tauri::Builder::default()
        .setup(move |app| {
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                std::thread::sleep(FRONTEND_TIMEOUT);
                let timed_out = match watchdog_bridge.lock() {
                    Ok(mut bridge) => {
                        if watchdog.load(Ordering::Acquire) { false } else {
                            drop(bridge.ack.take());
                            true
                        }
                    }
                    Err(_) => true,
                };
                if timed_out { handle.exit(2); }
            });
            WebviewWindowBuilder::new(app, health_wire::HEALTH_WINDOW, WebviewUrl::App("index.html".into()))
                .visible(false)
                .data_directory(directory)
                .devtools(false)
                .use_https_scheme(false)
                .initialization_script(script)
                .on_navigation(|url| matches!(url.as_str(), health_wire::EMBEDDED_ROOT | health_wire::EMBEDDED_INDEX))
                .on_new_window(|_, _| NewWindowResponse::Deny)
                .build()?;
            Ok(())
        })
        // The health window has no ordinary app capability or plugin. Even an
        // unexpected app invocation is rejected and exits the health process.
        .invoke_handler(move |invoke| {
            let webview = invoke.message.webview();
            let handle = webview.app_handle().clone();
            let result = (|| -> Result<()> {
                let mut bridge = bridge.lock().map_err(|_| anyhow!("Private health session poisoned"))?;
                let result = bridge.complete(webview.label(), webview.url().map_err(anyhow::Error::from), invoke.message.command(), invoke.message.payload());
                if result.is_ok() { proof_result.store(true, Ordering::Release); }
                result
            })();
            match result {
                Ok(()) => {
                    invoke.resolver.resolve(());
                    handle.exit(0);
                }
                Err(error) => {
                    invoke.resolver.reject(error.to_string());
                    handle.exit(2);
                }
            }
            true
        })
        .build(context)?;
    let code = app.run_return(|_, _| {});
    ensure!(code == 0 && acknowledged.load(Ordering::Acquire), "Private health WebView exited without successful proof");
    Ok(())
}

#[cfg(test)]
#[path = "health_candidate_tests.rs"]
mod tests;
