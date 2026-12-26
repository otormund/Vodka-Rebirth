//! Explicit opt-in for the two signed experimental lanes. Downloads and
//! graphics settings cannot grant permission to select a model. The public
//! core independently checks consent, held bytes and its actual adapter.
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use std::{fs::File, path::Path};
use crate::{hardware::Hardware, rebirth_experimental_policy as policy, settings::Values};
use policy::{Approval, Lane, Selection};

fn effective_build()->&'static str { crate::qa_pair::activation_id() }
const LANES: [Lane;3] = [Lane::Latewarp,Lane::SignedNr,Lane::OpenNr];

// QA consent is a separate namespace, bound to the unique paired QA ID.
// Production continues to use exactly its existing signed release consent.
fn read_current_approval(base:&Path)->Result<Option<Approval>> {
    #[cfg(feature="rebirth-local-qa")]
    if crate::qa_pair::active(){return policy::read_qa_approval(base)}
    policy::read_approval(base)
}
fn write_current_approval(base:&Path,approval:Option<&Approval>)->Result<()> {
    #[cfg(feature="rebirth-local-qa")]
    if crate::qa_pair::active(){return policy::write_qa_approval(base,approval)}
    policy::write_approval(base,approval)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LaneStatus {
    id: &'static str,
    eligible: bool,
    reason: &'static str,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ActivationStatus {
    available: bool,
    selected: Option<&'static str>,
    review_required: bool,
    lanes: Vec<LaneStatus>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preview {
    id: &'static str,
    build_id: &'static str,
    sha256: &'static str,
    size: u64,
    member: &'static str,
}

// The primary NVIDIA hardware probe emits major.minor with a two-digit
// minor release. Do not guess from an unknown UMD string or a second adapter.
fn driver_number(text: Option<&str>) -> Option<u32> {
    let (major,minor) = text?.split_once('.')?;
    if major.is_empty() || major.len()>4 || minor.len()!=2 ||
        !major.bytes().chain(minor.bytes()).all(|b|b.is_ascii_digit()) { return None; }
    let number = major.parse::<u32>().ok()?.checked_mul(100)?.checked_add(minor.parse().ok()?)?;
    (number>0).then_some(number)
}

fn hardware_reason(lane: Lane, vendor: Option<u32>, gpu: Option<&str>, driver: Option<u32>) -> Option<&'static str> {
    let (Some(vendor),Some(gpu)) = (vendor,gpu) else { return Some("unsupportedHardware"); };
    if !policy::eligible_lane(lane,vendor,gpu,Some(u32::MAX)) { return Some("unsupportedHardware"); }
    if !policy::eligible_lane(lane,vendor,gpu,driver) { return Some("driverRequired"); }
    None
}

fn incompatible(lane: Lane, hardware: &Hardware) -> Option<&'static str> {
    hardware_reason(lane, hardware.vendor_id, hardware.gpu.as_deref(), driver_number(hardware.driver.as_deref()))
}

fn ensure_hardware(lane: Lane, hardware: &Hardware) -> Result<()> {
    match incompatible(lane, hardware) {
        None => Ok(()),
        Some("driverRequired") => bail!("{} requires a verified compatible NVIDIA driver",lane.id()),
        _ => bail!("{} is not compatible with the selected GPU",lane.id()),
    }
}

fn paired(base: &Path) -> Result<Vec<File>> {
    ensure!(cfg!(windows) && crate::rebirth_native_mod_policy::build_id_valid(effective_build()),
        "Install a signed, paired Rebirth release before enabling experimental runtimes");
    #[cfg(windows)]
    ensure!(base == crate::process::public_launch::actual_base()?, "Experimental consent requires the current Windows profile");
    let core = crate::rebirth::runner(base)?.context("Install the local Rebirth core first")?;
    crate::process::public_launch::pin_pair_readiness(&core)
}

pub(crate) fn unavailable(hardware: &Hardware, review_required: bool) -> ActivationStatus {
    ActivationStatus { available:false, selected:None, review_required,
        lanes: LANES.into_iter().map(|lane| LaneStatus { id:lane.id(),eligible:false,
            reason:incompatible(lane, hardware).unwrap_or("releaseRequired") }).collect() }
}

// Caller holds the local install/launcher lease. Status may revoke observed
// stale consent; malformed/linked records still require an explicit safe OFF.
pub(crate) fn status(base: &Path, hardware: &Hardware) -> Result<ActivationStatus> {
    if !crate::rebirth_native_mod_policy::build_id_valid(effective_build()) { return Ok(unavailable(hardware,false)); }
    let approval = read_current_approval(base);
    let present = !matches!(&approval,Ok(None));
    let Ok(_pins) = paired(base) else { return Ok(unavailable(hardware,present)); };
    let mut selected = None;
    let mut lanes = Vec::with_capacity(LANES.len());
    for lane in LANES {
        let reason = if let Some(reason) = incompatible(lane,hardware) { reason }
        else if let Ok(selection) = policy::scan(base,lane) {
            if approval.as_ref().ok().and_then(|a|a.as_ref()).is_some_and(|a|a.matches(effective_build(),&selection)) {
                selected=Some(lane.id());
            }
            "ready"
        } else { "notDownloaded" };
        lanes.push(LaneStatus{id:lane.id(),eligible:reason=="ready",reason});
    }
    if selected.is_none() && matches!(approval,Ok(Some(_))) { revoke(base)?; }
    Ok(ActivationStatus { available:true, selected, review_required:present && selected.is_none(), lanes })
}

pub(crate) fn preview(base: &Path, runtime_id: &str, hardware: &Hardware) -> Result<Preview> {
    let lane=Lane::parse(runtime_id).context("This experimental activation lane is not available")?;
    let _pins=paired(base)?;
    ensure_hardware(lane,hardware)?;
    let selection=policy::scan(base,lane)?;
    Approval::for_selection(effective_build(),&selection)?;
    Ok(Preview { id:lane.id(),build_id:effective_build(),sha256:lane.sha256(),size:lane.bytes(),member:lane.member() })
}

pub(crate) fn confirm(base: &Path, runtime_id: &str, build_id: &str, sha256: &str,
    license_accepted: bool, risk_accepted: bool, hardware: &Hardware) -> Result<ActivationStatus> {
    let lane=Lane::parse(runtime_id).context("This experimental activation lane is not available")?;
    ensure!(license_accepted && risk_accepted && build_id==effective_build() && sha256==lane.sha256(),
        "Review this exact release and experimental member and accept the applicable terms");
    let _pins=paired(base)?;
    ensure_hardware(lane,hardware)?;
    let selection=policy::scan(base,lane)?;
    let approval=Approval::for_selection(effective_build(),&selection)?;
    write_current_approval(base,Some(&approval))?;
    drop(selection);
    status(base,hardware)
}

pub(crate) fn revoke(base: &Path) -> Result<()> { write_current_approval(base,None) }

/// Normal Play only, under authenticated pair and installation leases. The
/// Selection pins the exact read-only model until the child exits; no saved
/// graphics option, path override or import can create this selection.
pub(crate) fn approved_launch(base: &Path, build: &str, hardware: &Hardware) -> Result<Option<Selection>> {
    let Some(approval)=read_current_approval(base).context("Could not read experimental consent. Disable the experimental runtime to continue.")? else { return Ok(None); };
    let verified = (|| -> Result<Selection> {
        ensure!(approval.build_id==build,"Experimental consent is for a different Rebirth build");
        ensure_hardware(approval.lane,hardware)?;
        let selection=policy::scan(base,approval.lane)?;
        ensure!(approval.matches(build,&selection),"Experimental runtime bytes changed");
        Ok(selection)
    })();
    match verified {
        Ok(selection) => Ok(Some(selection)),
        Err(error) => { revoke(base)?; Err(error).context("Experimental permission was revoked; review it again or Play without it.") }
    }
}

fn validate_lane_settings(lane: Lane, values: &Values) -> Result<()> {
    let enabled=values.get(lane.setting_key()).is_some_and(|value|value=="on");
    let fg=values.get("frame_generation").is_some_and(|value|!matches!(value.as_str(),"off"|"default"));
    ensure!(!enabled || !fg,"{} requires Frame Generation off in this experimental phase",lane.id());
    Ok(())
}

pub(crate) fn validate_settings(selection: Option<&Selection>, values: &Values) -> Result<()> {
    if let Some(selection)=selection { validate_lane_settings(selection.lane,values)?; }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actual_driver_format_and_conservative_signed_hardware_estimate() {
        assert_eq!(driver_number(Some("621.47")),Some(62147));
        assert_eq!(driver_number(Some("610.88")),Some(61088));
        for bad in [None,Some("UMD 32.0.15.7242"),Some("610.8"),Some("0.00"),Some("610.88 (NVIDIA)")] {
            assert!(driver_number(bad).is_none());
        }
        let ada=Some("NVIDIA GeForce RTX 4050 Laptop GPU");
        assert_eq!(hardware_reason(Lane::Latewarp,Some(0x10de),ada,Some(62147)),None);
        assert_eq!(hardware_reason(Lane::SignedNr,Some(0x10de),ada,Some(62147)),Some("unsupportedHardware"));
        let blackwell=Some("NVIDIA GeForce RTX 5070 Ti");
        assert_eq!(hardware_reason(Lane::SignedNr,Some(0x10de),blackwell,Some(61087)),Some("driverRequired"));
        assert_eq!(hardware_reason(Lane::SignedNr,Some(0x10de),blackwell,Some(61088)),None);
        assert_eq!(hardware_reason(Lane::Latewarp,Some(0x1002),ada,Some(62147)),Some("unsupportedHardware"));
    }

    #[test]
    fn experimental_consent_does_not_edit_graphics_and_enabled_lane_requires_fg_off() {
        for lane in LANES {
            let mut values=Values::new();
            values.insert("frame_generation".into(),"2x".into());
            assert!(validate_lane_settings(lane,&values).is_ok());
            values.insert(lane.setting_key().into(),"on".into());
            let before=values.clone();
            assert!(validate_lane_settings(lane,&values).is_err());
            assert_eq!(values,before);
            values.insert("frame_generation".into(),"off".into());
            assert!(validate_lane_settings(lane,&values).is_ok());
        }
    }

    #[cfg(windows)]
    #[test]
    fn ipc_only_accepts_three_catalog_lanes_and_exact_explicit_acknowledgements() {
        use serde_json::json;
        use crate::foundation::request;
        for action in ["experimental_activation_status","revoke_experimental_activation"] {
            assert!(request(action,&json!({})).is_ok());
            assert!(request(action,&json!({"path":"C:/elsewhere"})).is_err());
        }
        let build="abcdef123456-20261225000000";
        for lane in LANES {
            assert!(request("preview_experimental_activation",&json!({"runtimeId":lane.id()})).is_ok());
            let valid=json!({"runtimeId":lane.id(),"buildId":build,"sha256":lane.sha256(),"licenseAccepted":true,"riskAccepted":true});
            assert!(request("confirm_experimental_activation",&valid).is_ok());
            for (key,value) in [("riskAccepted",json!(false)), ("licenseAccepted",json!(false)), ("buildId",json!("dev")), ("sha256",json!("a".repeat(64))), ("path",json!("C:/elsewhere"))] {
                let mut bad=valid.clone(); bad[key]=value;
                assert!(request("confirm_experimental_activation",&bad).is_err());
            }
        }
        for id in ["dlss-int8","mfg","agility","../dlss-nr"] {
            assert!(request("preview_experimental_activation",&json!({"runtimeId":id})).is_err());
        }
    }
}
