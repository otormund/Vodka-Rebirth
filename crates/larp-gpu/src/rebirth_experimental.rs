//! Public core's in-process signed experimental lane. The launcher and core
//! authenticate user consent and fixed package bytes before this is set.
//! The private/internal test route (unset policy) retains legacy behavior.
use anyhow::{ensure, Context, Result};
use std::{fs::File, path::{Path, PathBuf}, sync::OnceLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignedLane { Latewarp, SignedNr, OpenNr }

pub struct Request<'a> {
    pub lane: SignedLane,
    pub path: &'a Path,
    pub file: &'a File,
    /// Shared launcher/core predicate, evaluated against the actual host
    /// adapter (not the launcher's preferred or title-emulated adapter).
    pub eligible: fn(u32, &str, Option<u32>) -> bool,
    /// Optional launcher-generated per-Play nonce. No evidence without it.
    pub proof_nonce: Option<&'a str>,
}

struct Permit {
    lane: SignedLane,
    path: PathBuf,
    eligible: fn(u32, &str, Option<u32>) -> bool,
    host_allowed: OnceLock<bool>,
    // A second reference to the original verified file. The app owns the
    // ancestor pins and its selection for the entire public Run.
    _file: File,
    proof: Option<proof::Reporter>,
}

static PUBLIC: OnceLock<Option<Permit>> = OnceLock::new();

/// Only the authenticated core's public entry point calls this, once. Even
/// absent permission is recorded so public mode never searches legacy paths.
pub fn set_public_policy(request: Option<Request<'_>>) -> Result<()> {
    ensure!(PUBLIC.get().is_none(), "Public experimental policy already initialized");
    let permit = match request {
        None => None,
        Some(request) => {
            let expected=match request.lane {SignedLane::Latewarp=>"nvngx_latewarp.dll",SignedLane::SignedNr | SignedLane::OpenNr=>"nvngx_dlssnr.dll"};
            ensure!(request.path.is_absolute() && request.path.file_name().is_some_and(|n|n==expected),
                "Unexpected experimental model path");
            if request.lane == SignedLane::OpenNr {
                ensure!(request.proof_nonce.is_none(),"Unsigned openNR cannot request signed frame proof");
                ensure!(request.path.parent().and_then(Path::file_name).is_some_and(|n|n=="dlss-nr-compat")
                    && request.file.metadata()?.len()==276_162_560,
                    "Unexpected installed openNR package");
                // The authenticated core has verified this exact held
                // community package SHA-256 and consent. The original
                // direct runtime checks the hash and handle identity again.
            }else{
                crate::streamline::verify_signed_file(request.path,"NVIDIA Corporation",request.file)
                    .map_err(|e|anyhow::anyhow!("Experimental NVIDIA signature could not be verified offline: {e}"))?;
            }
            let proof = request.proof_nonce.and_then(|nonce|
                match proof::Reporter::start(request.lane,request.path,request.file,nonce) {
                    Ok(reporter)=>Some(reporter),
                    Err(error)=>{
                        tracing::warn!(%error,"Experimental frame proof unavailable");
                        None
                    }
                });
            Some(Permit { lane:request.lane,path:request.path.to_owned(),eligible:request.eligible,
                host_allowed:OnceLock::new(),_file:request.file.try_clone()?,proof })
        }
    };
    PUBLIC.set(permit).map_err(|_|anyhow::anyhow!("Public experimental policy already initialized"))
}

pub(crate) fn is_public() -> bool { PUBLIC.get().is_some() }

fn permits(public: Option<Option<SignedLane>>, lane: SignedLane) -> bool {
    match public { None=>true,Some(selected)=>selected==Some(lane) }
}

fn selected_lane() -> Option<Option<SignedLane>> {
    PUBLIC.get().map(|p|p.as_ref().map(|permit|permit.lane))
}

pub(crate) fn latewarp_permitted() -> bool { permits(selected_lane(),SignedLane::Latewarp) }
pub(crate) fn nr_permitted() -> bool {
    let selected=selected_lane();
    permits(selected,SignedLane::SignedNr) || permits(selected,SignedLane::OpenNr)
}

fn path_for(lane: SignedLane) -> Option<&'static Path> {
    PUBLIC.get()?.as_ref().filter(|p|p.lane==lane).map(|p|p.path.as_path())
}

pub(crate) fn latewarp_path() -> Option<&'static Path> { path_for(SignedLane::Latewarp) }
pub(crate) fn signed_nr_path() -> Option<&'static Path> { path_for(SignedLane::SignedNr) }
pub(crate) fn open_nr_path() -> Option<&'static Path> { path_for(SignedLane::OpenNr) }
pub(crate) fn open_nr_file() -> Option<&'static File> {
    PUBLIC.get()?.as_ref().filter(|p|p.lane==SignedLane::OpenNr).map(|p|&p._file)
}

fn actual_host_allowed(permit: &Permit, host: &crate::host::Host) -> bool {
    *permit.host_allowed.get_or_init(|| {
        let allowed=!crate::host::on_wine() && host.nr_adapter().is_some_and(|desc|{
            let name=String::from_utf16_lossy(&desc.Description);
            (permit.eligible)(desc.VendorId,&name,crate::dlss::driver_version())
        });
        if !allowed { tracing::warn!("Experimental NVIDIA runtime refused for the actual adapter or driver"); }
        allowed
    })
}

pub(crate) fn host_allowed(host: &crate::host::Host, lane: SignedLane) -> bool {
    if !is_public() { return true; }
    PUBLIC.get().and_then(Option::as_ref).is_some_and(|p|p.lane==lane && actual_host_allowed(p,host))
}

/// NGX takes local search directories, not an explicit feature-library
/// filepath. Supply only the exact consented model folder, after checking
/// actual adapter/driver. Do not intentionally discover an OTA model.
/// Driver-internal NGX behavior is not a controllable DLL loader here.
pub(crate) fn model_dir(host: &crate::host::Host) -> Option<String> {
    let permit=PUBLIC.get()?.as_ref()?;
    // The unsigned compatibility package is direct-only, never NGX-discovered.
    if permit.lane==SignedLane::OpenNr || !actual_host_allowed(permit,host) { return None; }
    permit.path.parent().and_then(Path::to_str).map(str::to_owned)
}

fn conflicts(asked: u32, generated: u32, xess_on: bool, xess_present: bool) -> bool {
    asked!=0 || generated!=0 || xess_on || xess_present
}

/// First experimental lane only operates with all frame generation off.
/// Covers the requested count and the existing generator across live edits.
pub(crate) fn fg_conflict() -> bool {
    is_public() && conflicts(crate::dlssfg::asked(),crate::dlssfg::generated_each(),crate::xefg::on(),crate::xefg::presents())
}

/// Report only a real completed, accepted direct picture using the selected
/// signed lane. No proof machinery/service runs for unselected Play or the
/// internal runner. The renderer never performs I/O or waits for proof.
pub(crate) fn proof_requested() -> bool {
    PUBLIC.get().and_then(Option::as_ref).is_some_and(|p|p.proof.is_some())
}

pub(crate) fn observe_present(nr_used: bool, warp_used: bool, result: i32, submission: u64, finished: u64) {
    let Some(permit)=PUBLIC.get().and_then(Option::as_ref) else { return; };
    let Some(proof)=permit.proof.as_ref() else { return; };
    let used=match permit.lane { SignedLane::Latewarp=>warp_used && !nr_used, SignedLane::SignedNr=>nr_used && !warp_used,
        SignedLane::OpenNr=>return };
    proof.observe(proof::enabled(permit.lane),used,result,submission,finished);
}

/// Invalidate pending evidence when a live setting changes or the host takes
/// the generated-present branch instead of the direct signed feature path.
pub(crate) fn invalidate_proof(lane: Option<SignedLane>) {
    if let Some(permit)=PUBLIC.get().and_then(Option::as_ref)
        && lane.is_none_or(|lane|lane==permit.lane)
        && let Some(proof)=permit.proof.as_ref() {
        proof.invalidate();
    }
}

mod proof {
    use super::*;
    use std::{
        ffi::OsString,
        io::Write,
        os::windows::{ffi::OsStringExt,fs::OpenOptionsExt,io::{AsRawHandle,FromRawHandle,OwnedHandle}},
        sync::{Arc,Mutex,atomic::{AtomicU64,Ordering},mpsc::{self,SyncSender}},
        time::{Duration,Instant},
    };
    use windows_sys::Win32::{
        Foundation::{ERROR_NO_MORE_FILES,GetLastError,INVALID_HANDLE_VALUE},
        Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION,GetFileInformationByHandle,GetFinalPathNameByHandleW},
        System::{Diagnostics::ToolHelp::{CreateToolhelp32Snapshot,MODULEENTRY32W,Module32FirstW,Module32NextW,TH32CS_SNAPMODULE,TH32CS_SNAPMODULE32},
            LibraryLoader::GetModuleFileNameW,Threading::GetCurrentProcessId},
    };

    const PERIOD: Duration=Duration::from_secs(2);
    const MAX_AGE: Duration=Duration::from_secs(4);

    fn id(lane: SignedLane) -> Option<&'static str> {
        match lane { SignedLane::Latewarp=>Some("dlss-latewarp"),SignedLane::SignedNr=>Some("dlss-nr"),SignedLane::OpenNr=>None }
    }

    pub(super) fn enabled(lane: SignedLane) -> bool {
        !fg_conflict() && match lane {
            SignedLane::Latewarp=>crate::framewarp::active(),
            SignedLane::SignedNr=>crate::dlss::nr::asked() && crate::dlss::nr::reserve_active(),
            SignedLane::OpenNr=>false,
        }
    }

    #[derive(Clone,Copy)]
    struct Signal { epoch:u64,accepted:Instant }

    #[derive(Default)]
    struct Progress {
        epoch:u64,
        // At most one accepted but still in-flight picture. Never wait.
        pending:Option<(u64,Instant)>,
        last_report:Option<Instant>,
    }

    impl Progress {
        fn observe(&mut self, epoch:u64, enabled:bool, used:bool, result:i32,
            submission:u64,finished:u64,now:Instant) -> Option<Signal> {
            if self.epoch!=epoch {
                self.epoch=epoch;self.pending=None;self.last_report=None;
            }
            if !enabled || result!=0 {
                self.pending=None;
                return None;
            }
            if self.pending.is_some_and(|(_,accepted)|now.saturating_duration_since(accepted)>MAX_AGE) {
                self.pending=None;
            }
            let mut complete=None;
            if self.pending.is_some_and(|(sent,_)|sent<=finished) {
                complete=self.pending.take().map(|(_,accepted)|accepted);
            }
            if used {
                if submission==0 || submission<=finished {
                    // Zero is Host::execute_own's synchronous-completion
                    // sentinel, or the existing waited Host::execute path.
                    complete=Some(now);
                } else if self.pending.is_none() {
                    self.pending=Some((submission,now));
                }
            }
            let accepted=complete?;
            if self.last_report.is_some_and(|last|now.saturating_duration_since(last)<PERIOD) { return None; }
            self.last_report=Some(now);
            Some(Signal{epoch,accepted})
        }
    }

    pub(super) struct Reporter {
        epoch:Arc<AtomicU64>,
        progress:Mutex<Progress>,
        send:SyncSender<Signal>,
    }

    impl Reporter {
        pub(super) fn start(lane:SignedLane,path:&Path,file:&File,nonce:&str) -> Result<Self> {
            ensure!(nonce.len()==32 && nonce.bytes().all(|b|b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                "Invalid experimental frame proof nonce");
            let expected=FileIdentity::of(file).ok_or_else(||anyhow::anyhow!("Cannot identify approved experimental model"))?;
            let name=path.file_name().and_then(|n|n.to_str()).context("Missing experimental model name")?.to_owned();
            let held=file.try_clone()?;
            let proof_id=id(lane).context("Unsigned openNR cannot emit signed frame proof")?;
            let line=format!("REBIRTH_EXPERIMENTAL_PROOF_V1 {nonce} {proof_id}\n");
            let (send,receive)=mpsc::sync_channel::<Signal>(1);
            let epoch=Arc::new(AtomicU64::new(1));
            let current=epoch.clone();
            std::thread::Builder::new().name("rebirth-experimental-proof".into()).spawn(move|| {
                // One worker performs occasional read-only module identity
                // checks and writes a short record. No rendering-thread I/O.
                let _held=held;
                while let Ok(signal)=receive.recv() {
                    let fresh=|| signal.epoch==current.load(Ordering::Acquire)
                        && signal.accepted.elapsed()<=MAX_AGE && enabled(lane);
                    if !fresh() || !loaded_model_matches(&name,&expected) || !fresh() { continue; }
                    let stdout=std::io::stdout();
                    let mut stdout=stdout.lock();
                    if !fresh() { continue; }
                    if stdout.write_all(line.as_bytes()).and_then(|_|stdout.flush()).is_err() { break; }
                }
            })?;
            Ok(Self{epoch,progress:Mutex::new(Progress::default()),send})
        }

        pub(super) fn invalidate(&self) {
            self.epoch.fetch_add(1,Ordering::AcqRel);
        }

        pub(super) fn observe(&self,enabled:bool,used:bool,result:i32,submission:u64,finished:u64) {
            let epoch=self.epoch.load(Ordering::Acquire);
            let mut progress=self.progress.lock().unwrap_or_else(|e|e.into_inner());
            if let Some(signal)=progress.observe(epoch,enabled,used,result,submission,finished,Instant::now()) {
                // Bounded/nonblocking, even if stdout or module enumeration stalls.
                let _=self.send.try_send(signal);
            }
        }
    }

    #[derive(Debug,PartialEq,Eq)]
    struct FileIdentity {
        volume:u32,
        index:[u32;2],
        normalized_path:Vec<u16>,
    }

    impl FileIdentity {
        fn of(file:&File)->Option<Self> {
            let raw=file.as_raw_handle();
            let mut info:BY_HANDLE_FILE_INFORMATION=unsafe{std::mem::zeroed()};
            // SAFETY: live held file and correctly sized plain output.
            if unsafe{GetFileInformationByHandle(raw,&mut info)}==0 || info.nNumberOfLinks!=1 || info.dwFileAttributes&0x410!=0 {
                return None;
            }
            let mut path=vec![0u16;32768];
            // SAFETY: live file and writable normalized DOS-path buffer.
            let len=unsafe{GetFinalPathNameByHandleW(raw,path.as_mut_ptr(),path.len() as u32,0)} as usize;
            if len==0 || len>=path.len(){return None;}
            path.truncate(len);
            Some(Self {volume:info.dwVolumeSerialNumber,index:[info.nFileIndexHigh,info.nFileIndexLow],normalized_path:path})
        }
    }

    /// Inspect the real loaded module, not merely the offered model folder.
    /// Unknown, aliased, multiple or vendor-cache copies never prove the
    /// approved package. No LoadLibrary or driver call is made here.
    fn loaded_model_matches(name:&str, expected:&FileIdentity)->bool {
        // SAFETY: snapshot queries the current process only, read-only.
        let raw=unsafe{CreateToolhelp32Snapshot(TH32CS_SNAPMODULE|TH32CS_SNAPMODULE32,GetCurrentProcessId())};
        if raw==INVALID_HANDLE_VALUE || raw.is_null(){return false;}
        // SAFETY: New live snapshot handle from this call.
        let snapshot=unsafe{OwnedHandle::from_raw_handle(raw)};
        let mut entry:MODULEENTRY32W=unsafe{std::mem::zeroed()};
        entry.dwSize=std::mem::size_of::<MODULEENTRY32W>() as u32;
        // SAFETY: exact initialized MODULEENTRY32W output.
        if unsafe{Module32FirstW(snapshot.as_raw_handle(),&mut entry)}==0{return false;}
        let mut match_identity=None;
        for _ in 0..4096 {
            let len=entry.szModule.iter().position(|&v|v==0).unwrap_or(entry.szModule.len());
            if String::from_utf16_lossy(&entry.szModule[..len]).eq_ignore_ascii_case(name) {
                if match_identity.is_some(){return false;}
                let mut path=vec![0u16;32768];
                // SAFETY: snapshot gave the current module and the output
                // buffer is writable. A raced unload fails closed.
                let len=unsafe{GetModuleFileNameW(entry.hModule,path.as_mut_ptr(),path.len() as u32)} as usize;
                if len==0 || len>=path.len(){return false;}
                let path=PathBuf::from(OsString::from_wide(&path[..len]));
                let Ok(file)=File::options().read(true).share_mode(1).custom_flags(0x00200000).open(path) else{return false;};
                let Some(identity)=FileIdentity::of(&file) else{return false;};
                match_identity=Some(identity);
            }
            // SAFETY: same live snapshot and correct output struct.
            if unsafe{Module32NextW(snapshot.as_raw_handle(),&mut entry)}==0 {
                return unsafe{GetLastError()}==ERROR_NO_MORE_FILES && match_identity.as_ref()==Some(expected);
            }
        }
        false
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn only_used_accepted_retired_pictures_prove_the_lane_and_throttle() {
            let now=Instant::now();
            let mut p=Progress::default();
            assert!(p.observe(1,true,false,0,0,0,now).is_none()); // merely ready
            assert!(p.observe(1,true,true,1,0,0,now).is_none()); // occluded
            assert!(p.observe(1,true,true,-1,0,0,now).is_none());
            assert!(p.observe(1,false,true,0,0,0,now).is_none()); // off or FG
            assert!(p.observe(1,true,true,0,12,11,now).is_none()); // not retired
            assert!(p.observe(1,true,false,0,13,11,now).is_none());
            assert!(p.observe(1,true,false,0,13,12,now).is_some()); // accepted earlier, now completed
            assert!(p.observe(1,true,true,0,0,20,now+Duration::from_secs(1)).is_none());
            assert!(p.observe(1,true,true,0,0,20,now+PERIOD).is_some());
        }

        #[test]
        fn stale_pending_epoch_or_failed_present_cannot_become_verified() {
            let now=Instant::now();
            let mut p=Progress::default();
            assert!(p.observe(1,true,true,0,40,39,now).is_none());
            assert!(p.observe(2,true,false,0,41,40,now).is_none()); // toggle/restart
            assert!(p.observe(2,true,true,0,42,41,now).is_none());
            assert!(p.observe(2,true,false,1,43,42,now).is_none()); // failed present
            assert!(p.observe(2,true,false,0,44,43,now).is_none());
            assert!(p.observe(2,true,true,0,45,44,now).is_none());
            assert!(p.observe(2,true,false,0,46,45,now+MAX_AGE+PERIOD).is_none());
        }

        #[test]
        fn held_file_identity_refuses_other_same_bytes_and_unloaded_fixture() {
            let exe=std::env::current_exe().unwrap();
            let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let root=exe.parent().unwrap().join(format!("rebirth-proof-fixture-{}-{nonce}",std::process::id()));
            std::fs::create_dir(&root).unwrap();
            let a=root.join("rebirth-never-loaded-fixture.dll");
            let b=root.join("other-fixture.dll");
            std::fs::write(&a,b"not a DLL").unwrap();
            std::fs::write(&b,b"not a DLL").unwrap();
            let held=File::options().read(true).share_mode(1).open(&a).unwrap();
            let expected=FileIdentity::of(&held).unwrap();
            let same=File::options().read(true).share_mode(1).open(&a).unwrap();
            let other=File::options().read(true).share_mode(1).open(&b).unwrap();
            assert_eq!(FileIdentity::of(&same).as_ref(),Some(&expected));
            assert_ne!(FileIdentity::of(&other).as_ref(),Some(&expected));
            assert!(!loaded_model_matches("rebirth-never-loaded-fixture.dll",&expected));
            drop(held);drop(same);drop(other);
            std::fs::remove_file(a).unwrap();std::fs::remove_file(b).unwrap();std::fs::remove_dir(root).unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn public_policy_only_admits_one_lane_and_private_path_is_unchanged() {
        for lane in [SignedLane::Latewarp,SignedLane::SignedNr,SignedLane::OpenNr] {
            assert!(permits(None,lane));
            assert!(!permits(Some(None),lane));
            for selected in [SignedLane::Latewarp,SignedLane::SignedNr,SignedLane::OpenNr] {
                assert_eq!(permits(Some(Some(selected)),lane),selected==lane);
            }
        }
    }

    #[test]
    fn experimental_foreground_and_live_fg_conflict_is_fail_closed() {
        assert!(!conflicts(0,0,false,false));
        for (asked,generated,xess_on,xess_present) in [(1,0,false,false),(0,1,false,false),(0,0,true,false),(0,0,false,true)] {
            assert!(conflicts(asked,generated,xess_on,xess_present));
        }
    }
}
