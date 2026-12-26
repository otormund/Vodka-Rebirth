use super::*;
use std::os::windows::io::FromRawHandle;
use windows::Win32::Foundation::{HANDLE,HANDLE_FLAG_INHERIT,HANDLE_FLAGS,SetHandleInformation};
const MODE: &str="REBIRTH_WORKER_FIXTURE_MODE";
const TXID: &str="0123456789abcdef0123456789abcdef";
const DIGEST: &str="0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const CHILD_FILTER: &str="updater::paired_worker::tests::worker_fixture_child";

#[test]
fn worker_fixture_child() {
    let Some(mode)=std::env::var_os(MODE) else { return; };
    let handles=health_wire::pipe_handles(&std::env::var(REQUEST_HANDLE_ENV).unwrap(),
        &std::env::var(ACK_HANDLE_ENV).unwrap()).unwrap();
    // Test-only child receives exactly these owned endpoints via inherited
    // HANDLE_LIST. Immediately clear inheritance before any work.
    let (mut request, mut ack)=unsafe {
        let read=HANDLE(handles.0 as _);let write=HANDLE(handles.1 as _);
        SetHandleInformation(read,HANDLE_FLAG_INHERIT.0,HANDLE_FLAGS(0)).unwrap();
        SetHandleInformation(write,HANDLE_FLAG_INHERIT.0,HANDLE_FLAGS(0)).unwrap();
        (File::from_raw_handle(read.0),File::from_raw_handle(write.0))
    };
    let binding=Binding::read_request(&mut request).unwrap();
    drop(request);
    let child=std::process::id();
    assert_eq!(binding.child_pid(),child);
    let mut session=health_wire::HealthSession::new(binding.clone(),child,binding.worker_pid(),binding.manifest_digest(),TXID).unwrap();
    let mut frame=session.complete(health_wire::HEALTH_WINDOW,health_wire::EMBEDDED_INDEX,health_wire::PROTOCOL,TXID).unwrap().to_vec();
    match mode.to_str().unwrap() {
        "wrong" => frame[56]^=1,
        "short" => { frame.pop(); },
        "extra" => frame.push(0x5a),
        _=>(),
    }
    ack.write_all(&frame).unwrap();
    if mode=="hang" { std::thread::sleep(Duration::from_secs(2)); }
    drop(ack);
    if mode=="exitfail" { std::process::exit(7); }
}
fn fixture(mode:&str)->Result<Probe> {
    spawn_probe(&std::env::current_exe()?,
        &[OsString::from("--exact"),OsString::from(CHILD_FILTER),OsString::from("--nocapture")],
        &[(OsString::from(MODE),OsString::from(mode))])
}
#[test]
fn phase_c_worker_explicit_handle_list_excludes_extra_inheritable_pipe() {
    let (read,write)=pipe().unwrap();
    let extra=inheritable(&write).unwrap(); // deliberately NOT in child handle list
    let mut child=fixture("valid").unwrap();
    drop(write);drop(extra);
    assert!(broken_pipe(&read).unwrap(),"Unrelated inheritable pipe leaked into worker child");
    let proof=child.await_health(TXID,DIGEST,Duration::from_secs(5)).unwrap();
    assert_eq!(proof.binding.child_pid(), child.process.pid);
    assert_eq!(child.process.wait_exit(Duration::ZERO).unwrap(),Some(0));
}
#[test]
fn phase_c_worker_health_ack_requires_exact_frame_eof_and_successful_child_exit() {
    for mode in ["valid","wrong","short","extra","exitfail"] {
        let mut child=fixture(mode).unwrap();
        let outcome=child.await_health(TXID,DIGEST,Duration::from_secs(5));
        assert_eq!(outcome.is_ok(),mode=="valid","{mode}");
        assert!(child.process.wait_exit(Duration::from_secs(5)).unwrap().is_some());
    }
}
#[test]
fn phase_c_worker_timeout_does_not_claim_exit_or_kill_candidate() {
    let mut child=fixture("hang").unwrap();
    let start=Instant::now();
    assert!(child.await_health(TXID,DIGEST,Duration::from_millis(100)).is_err());
    assert!(start.elapsed()<Duration::from_secs(1));
    assert_eq!(child.process.wait_exit(Duration::ZERO).unwrap(),None);
    assert_eq!(child.process.wait_exit(Duration::from_secs(5)).unwrap(),Some(0));
}
#[test]
fn phase_c_worker_go_and_exact_parent_process_exit_are_both_required() {
    // Child remains alive waiting for its request; the gate borrows its
    // exact PROCESS identity, not a PID enumeration or a fabricated status.
    let mut child=fixture("valid").unwrap();
    let parent=windows::Win32::System::Threading::GetCurrentProcessId;
    let helper=unsafe { parent() };
    let binding=Binding::from_hex(TXID,DIGEST,[3;32],helper,child.process.pid).unwrap();
    let process=ProcessHandle { handle: child.process.handle.try_clone().unwrap(), pid:child.process.pid };
    let mut gate=HandoffGate::new(binding.clone(),process).unwrap();
    assert!(gate.permit(Duration::ZERO).is_err());
    assert_eq!(gate.ready().unwrap(),handoff_frame(&binding,READY_MAGIC));
    assert!(gate.permit(Duration::ZERO).is_err());
    gate.accept_go(&handoff_frame(&binding,GO_MAGIC)).unwrap();
    assert!(gate.permit(Duration::ZERO).is_err(),"Live old parent was treated as exited");
    child.await_health(TXID,DIGEST,Duration::from_secs(5)).unwrap();
    let token=gate.permit(Duration::from_secs(1)).unwrap();
    assert_eq!(token.binding,binding);
}
