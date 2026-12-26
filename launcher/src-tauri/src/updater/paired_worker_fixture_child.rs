//! Standalone synthetic Windows health executable for E2E updater tests.
//! Compiled into a tempfile by the test, never shipped or executed as game.
#[path="health_wire.rs"]
mod health_wire;
use std::{fs::File, io::Write, os::windows::io::FromRawHandle};
fn main() {
    let args:Vec<_>=std::env::args_os().skip(1).collect();
    // Test-only signed old launcher fixture. Keep its exact mapped image
    // live while the real preparation path reads and pins it.
    if args.as_slice()==[std::ffi::OsString::from("--fixture-old-wait")] {
        let stop=std::path::PathBuf::from(std::env::var_os("REBIRTH_WORKER_FIXTURE_STOP").unwrap());
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(10);
        while !stop.exists() && std::time::Instant::now()<deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        return;
    }
    let read=std::env::var(health_wire::REQUEST_HANDLE_ENV).unwrap();
    let write=std::env::var(health_wire::ACK_HANDLE_ENV).unwrap();
    let (read,write)=health_wire::requested_with_handles(args.iter().map(|s|s.as_os_str()),Some(&read),Some(&write)).unwrap().unwrap();
    // SAFETY: only the test worker creates these exact inherited endpoints.
    let (request,mut ack)=unsafe { (File::from_raw_handle(read as _),File::from_raw_handle(write as _)) };
    let binding=health_wire::Binding::read_request(request).unwrap();
    let proof="0123456789abcdef0123456789abcdef";
    let mut session=health_wire::HealthSession::new(binding.clone(),std::process::id(),binding.worker_pid(),
        binding.manifest_digest(),proof).unwrap();
    let mut result=session.complete(health_wire::HEALTH_WINDOW,health_wire::EMBEDDED_INDEX,
        health_wire::PROTOCOL,proof).unwrap();
    if std::env::var_os("REBIRTH_WORKER_FIXTURE_MODE").as_deref()==Some(std::ffi::OsStr::new("wrong")) {
        result[56]^=1;
    }
    ack.write_all(&result).unwrap();
}
