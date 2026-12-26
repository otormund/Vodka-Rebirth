//! The original NVIDIA shader-heap profile change, made only after a
//! reviewed explicit launcher action. No core process, startup write, UAC
//! shell, arbitrary path or registry approval is needed.
use super::{Application,Failure,Handle,Profile,Session,Setting,api,from_text,ok,text,version,zeroed};
use anyhow::{Context,Result,ensure};
use serde::Serialize;
use sha2::{Digest,Sha256};
use std::{path::{Path,PathBuf},sync::Mutex,time::{Duration,Instant}};

const SETTING:u32=0x001A_BC0F;
const BIT:u32=0x4000_0000;
const OWN_PROFILE:&str="larp"; // original upstream profile, may be shared
const PROFILE_NOT_FOUND:i32=-163;
const SETTING_NOT_FOUND:i32=-160;
const INVALID_USER_PRIVILEGE:i32=-137;
const UNAVAILABLE:i32=-3;
const TOKEN_TTL:Duration=Duration::from_secs(10*60);
type DriverResult<T>=std::result::Result<T,Failure>;

#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
enum Action{ExistingApplication,AddApplication,CreateProfile}
#[derive(Debug,Clone,PartialEq,Eq,Serialize)]
struct Previous{value:u32,kind:u32,location:u32,predefined:bool}
#[derive(Debug,Clone,PartialEq,Eq,Serialize)]
struct Observed{
    action:Action,profile:String,applications:u32,predefined:bool,
    application:Option<String>,prior:Option<Previous>,
}
#[derive(Debug,Clone,PartialEq,Eq,Serialize)]
struct Plan{
    exe:String,build_id:String,observed:Observed,after:u32,
}
impl Plan{
    fn new(exe:&str,build_id:&str,observed:Observed)->Result<Self>{
        ensure!(crate::rebirth_native_mod_policy::build_id_valid(build_id)
            && !exe.is_empty() && !observed.profile.is_empty(),"Invalid paired NVIDIA profile plan");
        ensure!(observed.prior.as_ref().is_none_or(|prior|prior.kind==0),
            "The NVIDIA shader heap setting is not a DWORD; nothing changed");
        let after=observed.prior.as_ref().map_or(0,|prior|prior.value)|BIT;
        Ok(Self{exe:exe.to_owned(),build_id:build_id.to_owned(),observed,after})
    }
    fn needs_change(&self)->bool{
        self.observed.action!=Action::ExistingApplication
            || self.observed.prior.as_ref().map_or(0,|prior|prior.value)!=self.after
    }
    fn fingerprint(&self)->Result<String>{
        let mut hash=Sha256::new();hash.update(b"Rebirth/NVIDIA-profile-review/v1\0");
        hash.update(serde_json::to_vec(self)?);
        Ok(format!("{:x}",hash.finalize()))
    }
}
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub(crate) struct Preview{
    token:String,app:String,exe:String,profile:String,applications:u32,predefined:bool,
    action:Action,association:Option<String>,previous:Option<u32>,value:u32,needs_change:bool,
}
#[derive(Debug,Serialize)]
pub(crate) struct Outcome{status:&'static str,code:Option<i32>,step:Option<&'static str>}
impl Outcome{
    fn new(status:&'static str)->Self{Self{status,code:None,step:None}}
    fn applied()->Self{Self::new("applied")}
    fn driver_error(step:&'static str,code:i32,save_attempted:bool)->Self{
        let status=if code==INVALID_USER_PRIVILEGE{"administratorRequired"}else if save_attempted{"verifyUnknown"}else{"failed"};
        Self{status,code:Some(code),step:Some(step)}
    }
}

fn guarded_change(fingerprint:&str,actual:&Plan,apply:impl FnOnce()->Outcome)->Result<Outcome>{
    if actual.fingerprint()?!=fingerprint{return Ok(Outcome::new("stale"))}
    if !actual.needs_change(){return Ok(Outcome::new("alreadySet"))}
    Ok(apply())
}
struct Issued{token:String,fingerprint:String,at:Instant}
static ISSUED:Mutex<Option<Issued>>=Mutex::new(None);
fn remember(slot:&mut Option<Issued>,token:String,fingerprint:String,at:Instant){
    *slot=Some(Issued{token,fingerprint,at});
}
fn take(slot:&mut Option<Issued>,token:&str,now:Instant)->Option<String>{
    if slot.as_ref().is_some_and(|issued|now.checked_duration_since(issued.at).is_none_or(|age| age>=TOKEN_TTL)){
        *slot=None;
    }
    if slot.as_ref().is_some_and(|issued|issued.token==token){slot.take().map(|issued|issued.fingerprint)}else{None}
}

fn paired(base:&Path)->Result<(PathBuf,&'static str,Vec<std::fs::File>)>{
    ensure!(base==crate::rebirth::root()? && base==crate::process::public_launch::actual_base()?,
        "Only the current local Rebirth installation is allowed");
    let exe=crate::rebirth::runner(base)?.context("Install the local Rebirth core first")?;
    let pins=crate::process::public_launch::pin_pair_readiness(&exe)?;
    let build=crate::qa_pair::activation_id();
    ensure!(crate::rebirth_native_mod_policy::build_id_valid(build),"A verified paired Rebirth build is required");
    Ok((exe,build,pins))
}
fn prior(session:&Session,profile:Handle)->DriverResult<Option<Previous>>{
    let mut setting=zeroed::<Setting>();setting.version=version::<Setting>();
    // SAFETY: the profile belongs to this live session and the structure has
    // the original NVAPI DWORD setting layout.
    match unsafe{(session.api.get_setting)(session.handle,profile,SETTING,&mut *setting)}{
        0=>Ok(Some(Previous{value:setting.current.dword,kind:setting.kind,
            location:setting.location,predefined:setting.is_current_predefined!=0})),
        SETTING_NOT_FOUND=>Ok(None),
        status=>Err(("NvAPI_DRS_GetSetting",status)),
    }
}
fn global(session:&Session)->DriverResult<Handle>{
    let f=session.api.get_current_global_profile.ok_or(("NvAPI_DRS_GetCurrentGlobalProfile",UNAVAILABLE))?;
    let mut profile:Handle=std::ptr::null_mut();
    // SAFETY: the live session and a writable profile handle.
    ok(unsafe{f(session.handle,&mut profile)},"NvAPI_DRS_GetCurrentGlobalProfile")?;
    if profile.is_null(){return Err(("No global profile identity",UNAVAILABLE))}
    Ok(profile)
}
fn inspect_profile(session:&Session,handle:Handle,global:Handle,action:Action,application:Option<String>)
    -> DriverResult<Observed>{
    if handle.is_null()||handle==global{return Err(("Refusing a global/base profile target",UNAVAILABLE))}
    let info=session.info(handle)?;
    let name=from_text(&info.name);
    if name.is_empty()||name.contains('\u{fffd}'){return Err(("Unclear NVIDIA profile name",UNAVAILABLE))}
    let prior=prior(session,handle)?;
    if prior.as_ref().is_some_and(|p|p.kind!=0){return Err(("NVIDIA shader heap setting is not DWORD",UNAVAILABLE))}
    Ok(Observed{action,profile:name,applications:info.applications,predefined:info.is_predefined!=0,application,prior})
}
/// Only read methods here. Looking up a missing association never creates it.
fn inspect(session:&Session,exe:&Path)->DriverResult<(Observed,Option<Handle>)>{
    let global=global(session)?;
    if let Some((handle,app))=session.find(exe)?{
        let application=from_text(&app.name);
        let full=exe.to_str().ok_or(("Invalid paired runner path",UNAVAILABLE))?;
        let basename=exe.file_name().and_then(|n|n.to_str()).ok_or(("Invalid paired runner name",UNAVAILABLE))?;
        if !application.eq_ignore_ascii_case(basename)&&!application.eq_ignore_ascii_case(full){
            return Err(("The driver returned a different application association",UNAVAILABLE))
        }
        let observed=inspect_profile(session,handle,global,Action::ExistingApplication,Some(application))?;
        if observed.applications==0{return Err(("Invalid NVIDIA application profile",UNAVAILABLE))}
        return Ok((observed,Some(handle)))
    }
    // Original behavior: if absent, use the existing "larp" profile or
    // create it and add only the canonical runner's basename upon consent.
    let find=session.api.find_profile_by_name.ok_or(("NvAPI_DRS_FindProfileByName",UNAVAILABLE))?;
    if session.api.create_application.is_none(){return Err(("NvAPI_DRS_CreateApplication",UNAVAILABLE))}
    let mut name=text(OWN_PROFILE).expect("short constant profile name");
    let mut handle:Handle=std::ptr::null_mut();
    // SAFETY: session and fixed null-terminated name; no write.
    match unsafe{find(session.handle,name.as_mut_ptr(),&mut handle)}{
        0=>Ok((inspect_profile(session,handle,global,Action::AddApplication,None)?,Some(handle))),
        PROFILE_NOT_FOUND=>{
            if session.api.create_profile.is_none(){return Err(("NvAPI_DRS_CreateProfile",UNAVAILABLE))}
            let inherited=prior(session,global)?;
            if inherited.as_ref().is_some_and(|p|p.kind!=0){return Err(("Inherited shader heap setting is not DWORD",UNAVAILABLE))}
            Ok((Observed{action:Action::CreateProfile,profile:OWN_PROFILE.to_owned(),applications:0,
                predefined:false,application:None,prior:inherited},None))
        }
        status=>Err(("NvAPI_DRS_FindProfileByName",status)),
    }
}
fn error((step,status):Failure)->anyhow::Error{
    anyhow::anyhow!("NVIDIA profile could not be checked ({step}: {status}); nothing changed")
}
pub(crate) fn preview(base:&Path)->Result<Preview>{
    let (exe,build,_pins)=paired(base)?;
    let drv=api().map_err(error)?;
    let session=Session::open(drv).map_err(error)?;
    let (observed,_)=inspect(&session,&exe).map_err(error)?;
    let app=exe.file_name().and_then(|n|n.to_str()).context("Invalid paired runner name")?.to_owned();
    let plan=Plan::new(exe.to_str().context("Invalid paired runner path")?,build,observed)?;
    let token=crate::platform::proof_random_hex(32).context("Could not issue a profile review token")?;
    ensure!(token.len()==64,"Invalid profile review token");
    remember(&mut ISSUED.lock().unwrap_or_else(std::sync::PoisonError::into_inner),
        token.clone(),plan.fingerprint()?,Instant::now());
    Ok(Preview{token,app,exe:plan.exe.clone(),profile:plan.observed.profile.clone(),
        applications:plan.observed.applications,predefined:plan.observed.predefined,action:plan.observed.action,association:plan.observed.application.clone(),
        previous:plan.observed.prior.as_ref().map(|p|p.value),value:plan.after,needs_change:plan.needs_change()})
}

fn commit(session:&Session,exe:&Path,existing:Option<Handle>,plan:&Plan)->Outcome{
    let attempt=|| -> DriverResult<()>{
        let handle=if plan.observed.action==Action::CreateProfile{
            let create=session.api.create_profile.ok_or(("NvAPI_DRS_CreateProfile",UNAVAILABLE))?;
            let mut profile=zeroed::<Profile>();profile.version=version::<Profile>();
            profile.name=*text(OWN_PROFILE).expect("short constant name");
            let mut handle:Handle=std::ptr::null_mut();
            // SAFETY: this fixed original profile, the session, and a writable handle.
            ok(unsafe{create(session.handle,&mut *profile,&mut handle)},"NvAPI_DRS_CreateProfile")?;
            if handle.is_null()||handle==global(session)?{return Err(("Invalid or global created profile",UNAVAILABLE))}
            handle
        }else{existing.ok_or(("Missing reviewed profile handle",UNAVAILABLE))?};
        // Never remove/reassign an application, even if another tool made an
        // association while the dialog was open. Driver refuses an existing
        // association rather than stealing it; unsaved changes are discarded.
        if plan.observed.action!=Action::ExistingApplication{
            let add=session.api.create_application.ok_or(("NvAPI_DRS_CreateApplication",UNAVAILABLE))?;
            let basename=exe.file_name().and_then(|n|n.to_str()).ok_or(("Invalid paired executable name",UNAVAILABLE))?;
            if basename!="vodka.exe"{return Err(("Unexpected paired executable name",UNAVAILABLE))}
            let mut application=zeroed::<Application>();application.version=version::<Application>();
            application.name=*text(basename).ok_or(("Executable name too long",UNAVAILABLE))?;
            // SAFETY: original fixed application basename, live session/profile, typed structure.
            ok(unsafe{add(session.handle,handle,&mut *application)},"NvAPI_DRS_CreateApplication")?;
        }
        // New association/profile can change inheritance; recompute using the
        // same unsaved session and abort before SaveSettings if the reviewed
        // effective value is different.
        let current=prior(session,handle)?;
        let before=plan.observed.prior.as_ref().map_or(0,|p|p.value);
        if current.as_ref().is_some_and(|p|p.kind!=0)||current.as_ref().map_or(0,|p|p.value)!=before{
            return Err(("Effective reviewed shader heap value changed",UNAVAILABLE))
        }
        if before!=plan.after{
            let mut setting=zeroed::<Setting>();setting.version=version::<Setting>();
            setting.id=SETTING;setting.kind=0;setting.current.dword=plan.after;
            // SAFETY: fixed original DWORD setting, live profile and typed structure.
            ok(unsafe{(session.api.set_setting)(session.handle,handle,&mut *setting)},"NvAPI_DRS_SetSetting")?;
        }
        Ok(())
    };
    if let Err((step,code))=attempt(){return Outcome::driver_error(step,code,false)}
    if let Err((step,code))=session.save(){return Outcome::driver_error(step,code,true)}
    // Verify against the saved driver store, not the session just modified.
    let verified=Session::open(session.api).and_then(|fresh|inspect(&fresh,exe))
        .is_ok_and(|(o,_)|o.action==Action::ExistingApplication&&o.profile==plan.observed.profile
            &&o.prior.is_some_and(|p|p.kind==0&&p.value==plan.after));
    if verified{Outcome::applied()}else{Outcome::new("verifyUnknown")}
}
pub(crate) fn apply(base:&Path,token:&str,accepted_risk:bool)->Result<Outcome>{
    ensure!(accepted_risk&&crate::rebirth_native_mod_policy::lower_hex(token,64),"Explicit review and risk acceptance required");
    let Some(fingerprint)=take(&mut ISSUED.lock().unwrap_or_else(std::sync::PoisonError::into_inner),token,Instant::now())
        else{return Ok(Outcome::new("stale"))};
    let (exe,build,_pins)=paired(base)?;
    let drv=match api(){Ok(api)=>api,Err((step,code))=>return Ok(Outcome::driver_error(step,code,false))};
    let session=match Session::open(drv){Ok(s)=>s,Err((step,code))=>return Ok(Outcome::driver_error(step,code,false))};
    let (observed,handle)=match inspect(&session,&exe){Ok(o)=>o,Err((step,code))=>return Ok(Outcome::driver_error(step,code,false))};
    let plan=Plan::new(exe.to_str().context("Invalid paired runner path")?,build,observed)?;
    guarded_change(&fingerprint,&plan,||commit(&session,&exe,handle,&plan))
}

#[cfg(test)]
#[path="nvprofile_tests.rs"]
mod tests;