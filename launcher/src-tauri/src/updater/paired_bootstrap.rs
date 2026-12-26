//! Exact signed stable helper admission, provisioning and private startup.
//! Production requires an embedded release and configured signature pin;
//! no arbitrary executable or implicit helper replacement is accepted.
use super::{signed::*,signed_helper::*,*};
use std::{ffi::{OsStr,OsString}};
const WORKER_ARG:&str="--rebirth-update-worker";
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum BootstrapMode { StableOrProvision, Worker }
fn classify(own:&Path,args:&[OsString],markers:[bool;6])->Result<Option<BootstrapMode>>{
    let helper=own.file_name().is_some_and(|name|name.eq_ignore_ascii_case(OsStr::new(HELPER_NAME)));
    let mentioned=args.iter().any(|arg|arg.to_string_lossy().to_ascii_lowercase().starts_with(WORKER_ARG));
    let any=markers.iter().any(|&present|present);
    if !helper && !mentioned && !any { return Ok(None); }
    ensure!(helper,"Private bootstrap startup requires the exact helper executable name");
    if args.is_empty() && !any { return Ok(Some(BootstrapMode::StableOrProvision)); }
    if args==[OsString::from(WORKER_ARG)] && markers.iter().all(|&present|present) { return Ok(Some(BootstrapMode::Worker)); }
    bail!("Malformed private Rebirth bootstrap invocation")
}
use super::paired_tx::{HelperBundle,ProvisionPoint,Provisioned,open_helper_bundle as open_bundle,provision_helper as provision};

use super::paired_tx::{Engine,Input,Selection,Previous,ReceiptRef};
use super::paired_worker as worker;
use super::github::download::{self,Direction,InitialConsent,DownloadRequest};
use windows::{core::PCWSTR,Win32::{UI::WindowsAndMessaging::{
    MessageBoxW,MB_YESNO,MB_DEFBUTTON2,MB_ICONQUESTION,MB_OK,MB_ICONERROR,MB_ICONINFORMATION,IDYES}}};

/// Only this private signed bootstrap lane can construct a fresh install
/// permit. It binds the user-confirmed exact helper tag and authenticated
/// downloaded manifest identity, not a UI-supplied path.
pub(super) struct FreshPermit { tag:String,digest:String }
impl FreshPermit { pub(super) fn matches(&self,receipt:&ReceiptRef)->bool{
    self.tag==receipt.tag && self.digest==receipt.digest
} }

fn same_path(a:&Path,b:&Path)->bool{
    let mut a=a.components();let mut b=b.components();
    loop{ match (a.next(),b.next()){
        (Some(x),Some(y)) if x.as_os_str().eq_ignore_ascii_case(y.as_os_str())=>(),
        (None,None)=>return true,
        _=>return false,
    } }
}
fn wide(text:&str)->Vec<u16>{text.encode_utf16().chain([0]).collect()}
fn confirm(text:&str)->bool{
    let message=wide(text);let title=wide("Vodka Rebirth");
    // SAFETY: terminated UTF-16 buffers; native explicit default-No choice.
    unsafe{MessageBoxW(None,PCWSTR(message.as_ptr()),PCWSTR(title.as_ptr()),
        MB_YESNO|MB_DEFBUTTON2|MB_ICONQUESTION)==IDYES}
}
fn notice(text:&str,error:bool){
    let message=wide(text);let title=wide("Vodka Rebirth");
    // SAFETY: terminated UTF-16 buffers; user-visible native helper status.
    unsafe{MessageBoxW(None,PCWSTR(message.as_ptr()),PCWSTR(title.as_ptr()),
        MB_OK|if error{MB_ICONERROR}else{MB_ICONINFORMATION});}
}
fn release_key()->Result<[u8;32]>{
    ensure!(!cfg!(debug_assertions) && !tauri::is_dev(),"Signed updater requires an embedded release build");
    pinned_key()
}
/// Any active path, including an unsafe or non-directory name, must be
/// resolved before new preparation/relay. Errors are never interpreted as
/// absence. This is a read-only preliminary check; the engine independently
/// pins the actual fixed directories under all three exclusive leases.
fn exists_checked(path:&Path)->Result<bool>{
    crate::rebirth::check(path)?;
    match fs::symlink_metadata(path){
        Ok(_)=>Ok(true),
        Err(error) if error.kind()==std::io::ErrorKind::NotFound=>Ok(false),
        Err(error)=>Err(error.into()),
    }
}
fn compare_token_base(actual:PathBuf,configured:PathBuf)->Result<PathBuf>{
    ensure!(actual==configured,"Rebirth helper requires the actual Windows token user AppData path");
    Ok(actual)
}
fn actual_base()->Result<PathBuf>{
    let actual=compare_token_base(crate::process::public_launch::actual_base()?,crate::rebirth::root()?)?;
    ensure!(crate::platform::fixed_drive(&actual),"Stable Rebirth bootstrap requires a fixed local drive");
    Ok(actual)
}
fn fixed(base:&Path)->PathBuf{base.join("updates/bootstrap/v1").join(HELPER_NAME)}
fn receipt(evidence:&download::ReceiptEvidence)->ReceiptRef{
    ReceiptRef{tag:evidence.tag().into(),digest:evidence.digest().into(),zip_size:evidence.zip_size()}
}
fn finish(base:&Path,key:&[u8;32],outcome:worker::WorkerOutcome)->Result<()>{
    if outcome.rolled_back {
        notice(if outcome.installed.is_some(){
            "The signed update could not complete. The previous authenticated release was restored. Review native-code permissions again before using mods."
        }else{"The initial install was rolled back. No previous release was installed. Reopen the Rebirth bootstrap to retry."},true);
    }
    if let Some(expected)=outcome.installed.as_ref(){worker::relay_current(base,key,Some(expected))?;}
    Ok(())
}

/// Optional post-commit convenience, never part of the update transaction.
/// Hold the exact committed pair and receipt through consent and creation.
fn offer_initial_shortcut(
    base:&Path,key:&[u8;32],outcome:&worker::WorkerOutcome,
    ask:impl FnOnce()->bool,create:impl FnOnce(&Path)->Result<()>,warn:impl FnOnce(&anyhow::Error),
) {
    let result=(||->Result<()> {
        if outcome.rolled_back {return Ok(());}
        let Some(expected)=outcome.installed.as_ref() else{return Ok(());};
        let pinned=super::paired_tx::pin_current_relay(base,key,Some(expected))?;
        if ask(){create(pinned.path())?;}
        Ok(())
    })();
    if let Err(error)=result{warn(&error);}
}

fn stable_or_provision(own:&Path,base:&Path,key:&[u8;32])->Result<()>{
    let target=fixed(base);
    if !same_path(own,&target){
        let source=open_bundle(own.parent().context("Missing downloaded helper directory")?,key,false)?;
        ensure!(same_path(own,&source.path) && same_file::is_same_file(own,&source.path)?,
            "Downloaded helper does not match the exact signed adjacent bundle");
        if !confirm("Install the independently signed Vodka Rebirth bootstrap for this Windows user? This copies only the verified helper and its signed descriptor to the fixed Rebirth AppData directory. No existing helper, game files, saves, cache or mods will be overwritten."){return Ok(());}
        let result=provision(&source,base,key,true,|_|Ok(()))?;
        if !result.installed && !confirm("A verified Rebirth bootstrap is already installed. Reuse that exact existing helper without overwriting it?"){return Ok(());}
        return worker::relay_stable_helper(&result.bundle);
    }
    // Self verification pins the three exact fixed helper files. This
    // independent descriptor is not the core release receipt.
    let bundle=open_bundle(target.parent().context("Missing fixed helper parent")?,key,true)?;
    ensure!(same_path(own,&bundle.path) && same_file::is_same_file(own,&bundle.path)?,
        "Stable bootstrap does not match its independently signed executable");
    if exists_checked(&base.join("updates/v1/active"))?{
        return finish(base,key,worker::recover_pending(base,key)?);
    }
    if exists_checked(&base.join("updates/current"))?{
        return worker::relay_current(base,key,None);
    }
    // The download adapter additionally consumes its standard fixed helper
    // evidence. Keep the root-out exact pins and compare identities.
    let helper=verify_installed_helper(base)?;
    ensure!(helper.descriptor().digest()==bundle.digest,"Fixed helper descriptor changed before initial download");
    let tag=helper.descriptor().tag();
    let text=format!("Install signed Vodka Rebirth {tag} from the Rebirth GitHub release? Download and authenticate the exact core, launcher and shader pack. An unsigned or occupied existing install will never be overwritten.");
    if !confirm(&text){return Ok(());}
    let downloaded=download::download_initial_exact(&helper,InitialConsent::Confirmed)?;
    let candidate=receipt(downloaded.candidate());
    ensure!(candidate.tag==tag,"Initial package differs from confirmed bootstrap release");
    let selection=Selection{previous:Previous::EmptyPrevious,candidate:candidate.clone()};
    let data=downloaded.candidate();
    let engine=Engine::prepare(base,key,&selection,Input{previous:None,new_raw:data.raw(),new_sig:data.signature(),zip:downloaded.zip()})?;
    let permit=FreshPermit{tag:candidate.tag,digest:candidate.digest};
    let outcome=worker::run_fresh(engine,permit,base)?;
    offer_initial_shortcut(base,key,&outcome,
        ||confirm("Create a desktop shortcut for Vodka Rebirth? This opens the launcher, not Quick Play."),
        |launcher|crate::shortcut::create_installer_shortcut(base,launcher),
        |error|notice(&format!("The optional desktop shortcut was not created. Existing files were kept.\n\n{error:#}"),true));
    finish(base,key,outcome)
}

fn requested(own:&Path,mode:BootstrapMode)->Result<()>{
    // Both markers are embedded in the real reachable early entry. The
    // offline packager additionally verifies release provenance and signs
    // the literal helper descriptor; markers alone are not a trust source.
    std::hint::black_box(HELPER_PROTOCOL_MARKER);
    std::hint::black_box(HELPER_ENTRY_MARKER);
    let key=release_key()?;
    let base=actual_base()?;
    match mode{
        BootstrapMode::StableOrProvision=>stable_or_provision(own,&base,&key),
        BootstrapMode::Worker=>{
            let helper=open_bundle(fixed(&base).parent().context("Missing fixed helper directory")?,&key,true)?;
            ensure!(same_path(own,&helper.path) && same_file::is_same_file(own,&helper.path)?,
                "Worker must be the exact independently signed fixed helper");
            finish(&base,&key,worker::run_private_worker(&base,&key)?)
        }
    }
}
/// Called once before normal Tauri startup. Ordinary launcher and candidate
/// health requests are not worker requests. Any malformed helper invocation
/// is handled here and never falls through into normal UI.
pub(crate) fn run_bootstrap_requested()->Option<Result<()>>{
    let own=match std::env::current_exe(){Ok(path)=>path,Err(error)=>return Some(Err(error.into()))};
    let args:Vec<_>=std::env::args_os().skip(1).collect();
    let mode=match classify(&own,&args,worker::worker_markers()){
        Ok(None)=>return None,
        Ok(Some(mode))=>mode,
        Err(error)=>{notice(&format!("Private Rebirth bootstrap invocation refused.\n\n{error:#}"),true);return Some(Err(error));},
    };
    let outcome=requested(&own,mode);
    if let Err(error)=&outcome {
        notice(&format!("Rebirth bootstrap stopped safely. Existing files and update evidence were retained.\n\n{error:#}"),true);
    }
    Some(outcome)
}

/// Read-only capability probe. No network, state creation, or title access.
/// The explicit operation below always revalidates under the real leases.
pub(crate) fn install_ready(base:&Path,larp_exe:&Path)->bool{
    (||->Result<()>{
        let key=release_key()?;
        ensure!(base==actual_base()?
            && larp_exe==base.join("install/vodka.exe"),"Expected exact installed Rebirth paths");
        ensure!(!exists_checked(&base.join("updates/v1/active"))?,"Pending signed update recovery");
        let _helper=open_bundle(fixed(base).parent().context("Missing fixed helper directory")?,&key,true)?;
        let _pins=super::verify_public_install(base,larp_exe,&std::env::current_exe()?)?;
        ensure!(!exists_checked(&base.join("updates/v1/active"))?,"Pending signed update recovery");
        Ok(())
    })().is_ok()
}
/// Explicit forward-only operation for the root's public IPC, under the
/// existing settings/runner freeze. A query/check never calls this.
pub(crate) fn begin_authenticated_forward(base:&Path,larp_exe:&Path,tag:&str,manifest_sha256:&str)->Result<()>{
    let key=release_key()?;
    ensure!(base==actual_base()?
        && larp_exe==base.join("install/vodka.exe"),"Expected exact installed Rebirth paths");
    let helper=open_bundle(fixed(base).parent().context("Missing fixed helper directory")?,&key,true)?;
    ensure!(!exists_checked(&base.join("updates/v1/active"))?,"Pending signed update recovery");
    let request=DownloadRequest::new(tag,manifest_sha256)?;
    // Bounded, explicit GitHub-only selected download. Do not hold the file
    // transaction close gate while the user may cancel a long transfer.
    let downloaded=download::download_selected(&request,Direction::Update)?;
    let _transaction=super::begin_file_transaction()?;
    let old=downloaded.previous();let new=downloaded.candidate();
    let selection=Selection{previous:Previous::Installed(receipt(old)),candidate:receipt(new)};
    let engine=Engine::prepare(base,&key,&selection,Input{previous:Some((old.raw(),old.signature())),
        new_raw:new.raw(),new_sig:new.signature(),zip:downloaded.zip()})?;
    worker::begin_parent_handoff(&helper,engine)
    // Caller exits normally immediately on success. Only the signed helper
    // may apply, after its private READY/GO and exact parent PROCESS exit.
}

#[cfg(test)]
#[path="paired_bootstrap_tests.rs"]
mod tests;
