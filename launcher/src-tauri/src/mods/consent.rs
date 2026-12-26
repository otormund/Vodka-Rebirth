//! Explicit local mod permission, independent of config and mod profiles.
//! Actual execution is performed only by the separately authorized public core.
use super::*;
use crate::rebirth_native_mod_policy as policy;

fn effective_build() -> &'static str { crate::qa_pair::activation_id() }

// A developer QA pair uses its own already-created receipt namespace;
// neither QA nor a public release may consume or revoke the other's consent.
fn approval_base(base: &Path, qa: bool) -> PathBuf {
    if qa { base.join("local-qa") } else { base.to_owned() }
}
fn current_approval_base(base: &Path) -> PathBuf {
    approval_base(base, crate::qa_pair::active())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    available: bool,
    approved: bool,
    review_required: bool,
}

impl Status {
    pub(crate) fn unavailable() -> Self { Self { available: false, approved: false, review_required: false } }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preview {
    build_id: String,
    inventory_digest: String,
    entries: Vec<PreviewFile>,
}

#[derive(Serialize)]
struct PreviewFile {
    name: String,
    size: u64,
    blake3: String,
}

fn no_pending_profile(base: &Path) -> Result<()> {
    ensure!(!profiles::summary(base)?.pending, "Restore the interrupted mod profile before using native mods");
    Ok(())
}

fn paired(base: &Path) -> Result<Vec<fs::File>> {
    ensure!(cfg!(windows) && policy::build_id_valid(effective_build()), "Install a verified, paired Rebirth build to enable native mods");
    #[cfg(windows)]
    ensure!(base == crate::process::public_launch::actual_base()?, "Native mod permission must use the current Windows profile");
    let core = crate::rebirth::runner(base)?.context("Install the local Rebirth core first")?;
    crate::process::public_launch::pin_pair_readiness(&core)
}

/// With no consent record, status is purely informational and must not
/// contend with a settings/install mutation lease. An approval appearing
/// concurrently is still reported as off until the next refresh, never as on.
fn status_without_approval_at(consent_base: &Path, verify: impl FnOnce() -> Result<()>) -> Result<Option<Status>> {
    if !matches!(policy::read_approval(consent_base), Ok(None)) {
        return Ok(None);
    }
    verify()?;
    Ok(Some(Status { available: true, approved: false, review_required: false }))
}

pub(crate) fn status_without_approval(base: &Path) -> Result<Option<Status>> {
    status_without_approval_at(&current_approval_base(base), || {
        let _pins = paired(base)?;
        no_pending_profile(base)
    })
}
/// Only a successful status check of the local paired release exposes the
/// enable control. An old config flag or legacy ModList cannot authorize it.
pub(crate) fn status(base: &Path) -> Result<Status> {
    let approval = policy::read_approval(&current_approval_base(base));
    let present = !matches!(&approval, Ok(None));
    // Do not turn a temporary or malformed install/profile into a false
    // claim that the current build has no native-mod support.
    let _pins = paired(base)?;
    no_pending_profile(base)?;
    let available = true;
    let approved = if let Ok(Some(approval)) = &approval {
        let matches = policy::scan(base).is_ok_and(|selection| approval.matches(effective_build(), &selection));
        // Status checks on a paired release hold the operation/install
        // locks. Observed stale bytes cannot silently regain consent.
        if !matches { revoke(base)?; }
        matches
    } else { false };
    Ok(Status { available, approved, review_required: present && !approved })
}

pub(crate) fn preview(base: &Path) -> Result<Preview> {
    let _pins = paired(base)?;
    no_pending_profile(base)?;
    let selection = policy::scan(base)?;
    let approval = policy::Approval::for_selection(effective_build(), &selection)?;
    Ok(Preview {
        build_id: approval.build_id, inventory_digest: approval.inventory_digest,
        entries: selection.entries().iter().map(|item| PreviewFile {
            name: item.name.clone(), size: item.size, blake3: item.blake3.clone(),
        }).collect(),
    })
}

fn confirm_selection(base: &Path, consent_base: &Path, build: &str, expected_build: &str, digest: &str, accepted: bool) -> Result<()> {
    ensure!(accepted && build == expected_build && policy::build_id_valid(build), "Review the current Rebirth build and accept the native-code risk");
    let selected = policy::scan(base)?;
    let approval = policy::Approval::for_selection(build, &selected)?;
    ensure!(approval.inventory_digest == digest, "Native mod selection changed. Review the current files again.");
    policy::write_approval(consent_base, Some(&approval))
}

pub(crate) fn confirm(base: &Path, expected_build: &str, digest: &str, accepted: bool) -> Result<()> {
    let _pins = paired(base)?;
    no_pending_profile(base)?;
    confirm_selection(base, &current_approval_base(base), effective_build(), expected_build, digest, accepted)
}

/// Called before any launcher-managed file toggle/profile change. Even an
/// identical selection in a different profile requires a new explicit opt-in.
pub(crate) fn revoke(base: &Path) -> Result<()> {
    policy::write_approval(&current_approval_base(base), None)
}

/// Caller holds the signed paired install/run lease. No legacy config
/// parameter can turn this lane on. A changed inventory blocks launch and
/// clears that approval, requiring explicit re-review before execution.
pub(crate) fn approved_launch(base: &Path, build: &str) -> Result<Option<policy::Selection>> {
    approved_launch_scoped(base, &current_approval_base(base), build)
}
fn approved_launch_scoped(base: &Path, consent_base: &Path, build: &str) -> Result<Option<policy::Selection>> {
    let Some(approval) = policy::read_approval(consent_base).context("Could not read native mod permission. Disable native mods in Mods to continue.")? else { return Ok(None) };
    no_pending_profile(base)?;
    let selection = match policy::scan(base) {
        Ok(selection) => selection,
        Err(error) => {
            policy::write_approval(consent_base, None)?;
            return Err(error).context("Could not review local native mods. Permission was revoked; review the files again.");
        }
    };
    if !approval.matches(build, &selection) {
        policy::write_approval(consent_base, None)?;
        bail!("Native mod build or files changed. Review them again or launch with native mods off.");
    }
    Ok(Some(selection))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    const TEST_BUILD: &str = "abcdef123456-20261225000000";
    #[test]
    fn unapproved_status_is_informational_and_does_not_write_permission() -> Result<()> {
        let exe=std::env::current_exe()?;
        let temp=tempfile::tempdir_in(exe.parent().unwrap())?;
        let base=temp.path();
        let status=status_without_approval_at(base, || Ok(()))?.expect("unapproved status");
        assert!(status.available && !status.approved && !status.review_required);
        assert!(!base.join(policy::CONSENT_FILE).exists());
        assert!(status_without_approval_at(base, || anyhow::bail!("invalid paired install")).is_err());
        policy::write_approval(base, None)?;
        // An explicit off record is equivalent to no approval and changes nothing.
        let status=status_without_approval_at(base, || Ok(()))?.expect("off status");
        assert!(!status.approved);
        let approval=policy::Approval { build_id: TEST_BUILD.into(), inventory_digest: "a".repeat(64) };
        policy::write_approval(base, Some(&approval))?;
        assert!(status_without_approval_at(base, || panic!("existing approval requires serialized status"))?.is_none());
        assert_eq!(policy::read_approval(base)?,Some(approval));
        Ok(())
    }

    #[test]
    fn native_consent_ipc_rejects_paths_legacy_flags_and_unaccepted_or_stale_shapes() {
        use serde_json::json;
        use crate::foundation::request;
        for command in ["native_mod_status", "preview_native_mods", "revoke_native_mods"] {
            assert!(request(command, &json!({})).is_ok());
            for payload in [json!(null), json!([]), json!({"path":"C:/outside"}), json!({"enabled":true})] {
                assert!(request(command,&payload).is_err(), "{command}: {payload}");
            }
        }
        let valid = json!({"buildId":TEST_BUILD,"inventoryDigest":"a".repeat(64),"acceptedRisk":true});
        assert!(request("confirm_native_mods",&valid).is_ok());
        for (key, value) in [
            ("acceptedRisk",json!(false)), ("buildId",json!("dev")),
            ("inventoryDigest",json!("A".repeat(64))), ("inventoryDigest",json!("abc")),
            ("path",json!("C:/other")), ("disableNativeMods",json!(false)),
        ] {
            let mut payload = valid.clone();
            payload[key] = value;
            assert!(request("confirm_native_mods",&payload).is_err(), "{payload}");
        }
    }
    fn fake_dll(marker: u8) -> Vec<u8> {
        let mut bytes = vec![0;512];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[60..64].copy_from_slice(&64u32.to_le_bytes());
        bytes[64..68].copy_from_slice(b"PE\0\0");
        bytes[68..70].copy_from_slice(&0x8664u16.to_le_bytes());
        bytes[70..72].copy_from_slice(&1u16.to_le_bytes());
        bytes[84..86].copy_from_slice(&240u16.to_le_bytes());
        bytes[86..88].copy_from_slice(&0x2000u16.to_le_bytes());
        bytes[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
        bytes[511] = marker;
        bytes
    }

    #[test]
    fn qa_and_public_consent_records_are_independent_for_the_same_real_inventory() -> Result<()> {
        let exe=std::env::current_exe()?;
        let temp=tempfile::tempdir_in(exe.parent().unwrap())?;
        let base=temp.path();
        let qa=approval_base(base,true);
        fs::create_dir_all(base.join("install/mods"))?;
        fs::create_dir(&qa)?;
        let file=base.join("install/mods/test.dll");
        fs::write(&file,fake_dll(1))?;
        let digest=policy::scan(base)?.digest.clone();
        let qa_build="abcdef123456-20261225000001";
        confirm_selection(base,base,TEST_BUILD,TEST_BUILD,&digest,true)?;
        assert!(approved_launch_scoped(base,&qa,qa_build)?.is_none());
        confirm_selection(base,&qa,qa_build,qa_build,&digest,true)?;
        assert!(approved_launch_scoped(base,&qa,qa_build)?.is_some());
        assert!(approved_launch_scoped(base,base,TEST_BUILD)?.is_some());
        assert_eq!(policy::read_approval(base)?.unwrap().build_id,TEST_BUILD);
        assert_eq!(policy::read_approval(&qa)?.unwrap().build_id,qa_build);
        fs::write(&file,fake_dll(2))?;
        assert!(approved_launch_scoped(base,&qa,qa_build).is_err());
        assert!(policy::read_approval(&qa)?.is_none());
        // Observing stale bytes in QA does not silently rewrite public consent.
        assert_eq!(policy::read_approval(base)?.unwrap().build_id,TEST_BUILD);
        Ok(())
    }

    #[test]
    fn consent_is_exact_and_never_reactivated_after_observed_change_or_revoke() -> Result<()> {
        let exe = std::env::current_exe()?;
        let temp = tempfile::tempdir_in(exe.parent().unwrap())?;
        let base = temp.path();
        let dir = base.join("install/mods");
        fs::create_dir_all(&dir)?;
        let file = dir.join("test.dll");
        fs::write(&file, fake_dll(1))?;
        assert!(approved_launch_scoped(base,base,TEST_BUILD)?.is_none());
        let digest = policy::scan(base)?.digest.clone();
        assert!(confirm_selection(base,base,TEST_BUILD,TEST_BUILD,&digest,false).is_err());
        assert!(confirm_selection(base,base,TEST_BUILD,"abcdef123456-20261225000001",&digest,true).is_err());
        fs::write(&file, fake_dll(2))?;
        assert!(confirm_selection(base,base,TEST_BUILD,TEST_BUILD,&digest,true).is_err());
        fs::write(&file, fake_dll(1))?;
        confirm_selection(base,base,TEST_BUILD,TEST_BUILD,&digest,true)?;
        assert!(approved_launch_scoped(base,base,TEST_BUILD)?.is_some());
        fs::write(&file, fake_dll(2))?;
        assert!(approved_launch_scoped(base,base,TEST_BUILD).is_err());
        fs::write(&file, fake_dll(1))?;
        assert!(approved_launch_scoped(base,base,TEST_BUILD)?.is_none());
        confirm_selection(base,base,TEST_BUILD,TEST_BUILD,&digest,true)?;
        policy::write_approval(base,None)?;
        assert!(approved_launch_scoped(base,base,TEST_BUILD)?.is_none());
        Ok(())
    }
}
