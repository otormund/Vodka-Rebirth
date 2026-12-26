//! Dedicated unsigned owner-local QA pair. It is never a public release
//! trust fallback. Hold the exact source-built receipt and installed members
//! throughout the authorized run; the launcher independently pins them too.
use anyhow::{Context,Result,ensure};
use std::{fs::{self,File},io::{Read,Seek,SeekFrom},path::Path,collections::BTreeSet};
use crate::rebirth_native_mod_policy::{lower_hex,windows_files::{pin_chain,pin_file}};
use crate::rebirth_experimental_policy::windows_files::sha256;

#[path = "../../../crates/larp-core/src/rebirth_local_qa_policy.rs"]
mod policy;
include!(concat!(env!("OUT_DIR"),"/local_qa_paths.rs"));

pub(crate) fn mode()->bool { env!("CARGO_BIN_NAME") == "vodka-qa" }

pub(crate) fn consent_build_id()->Result<&'static str> {
    let qa=env!("VODKA_LOCAL_QA_ID");
    ensure!(mode() && env!("VODKA_BUILD_ID")=="dev" && policy::valid_qa_id(qa)
        && lower_hex(env!("VODKA_LOCAL_QA_SOURCE_STATE"),64),
        "Invalid dedicated local QA identity");
    ensure!(include_str!("../../../launcher/src-tauri/src/updater/update-public-key.hex")
        .trim_end_matches(['\r','\n']).is_empty(),"Local QA cannot use the production trust key");
    Ok(qa.strip_prefix("qa-").unwrap())
}

fn marker_matches(bytes:&[u8],qa:&str)->bool {
    let marker=format!("VODKA-REBIRTH-LOCAL-QA:{qa};");
    bytes.windows(crate::BUILD_ID.len()).any(|w|w==crate::BUILD_ID.as_bytes())
        && bytes.windows(marker.len()).any(|w|w==marker.as_bytes())
}

fn refuse_public_receipt(base:&Path)->Result<()> {
    let current=base.join("updates/current");
    larp_core::rebirth::check(&current)?;
    match fs::symlink_metadata(&current) {
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(()),
        Err(e)=>Err(e).context("Cannot safely inspect public release receipt"),
        Ok(_)=>anyhow::bail!("Local QA cannot adopt an installed public release"),
    }
}

fn shader_inventory(install:&Path)->Result<BTreeSet<String>> {
    let root=install.join("shader-replace");
    let mut observed=BTreeSet::new();
    for entry in fs::read_dir(&root)? {
        let entry=entry?;
        let name=entry.file_name().into_string().map_err(|_|anyhow::anyhow!("Invalid local QA shader name"))?;
        if name=="nvidia-od" {
            for child in fs::read_dir(entry.path())? {
                let child=child?;
                ensure!(child.file_type()?.is_file(),"Unexpected local QA shader directory");
                let child_name=child.file_name().into_string().map_err(|_|anyhow::anyhow!("Invalid local QA shader name"))?;
                ensure!(observed.insert(format!("shader-replace/nvidia-od/{child_name}")) && observed.len()<=EXPECTED_PATHS.len(),
                    "Unexpected local QA shader inventory");
            }
        }else{
            ensure!(entry.file_type()?.is_file(),"Unexpected local QA shader directory");
            ensure!(observed.insert(format!("shader-replace/{name}")) && observed.len()<=EXPECTED_PATHS.len(),
                "Unexpected local QA shader inventory");
        }
    }
    Ok(observed)
}

/// Caller has already checked the real profile, canonical own/parent paths,
/// inherited exclusive leases and no active transaction. This independent
/// verification binds the child to that exact owner-reviewed QA source pair.
pub(crate) fn verify_install(base:&Path)->Result<Vec<File>> {
    consent_build_id()?;
    refuse_public_receipt(base)?;
    let install=base.join("install");
    let receipt_path=base.join("local-qa/receipt.json");
    let mut pins=pin_chain(receipt_path.parent().unwrap())?;
    pins.extend(pin_chain(&install.join("shader-replace/nvidia-od"))?);
    let mut receipt_file=pin_file(&receipt_path)?;
    let mut raw=Vec::new();
    (&mut receipt_file).take(policy::RECEIPT_LIMIT+1).read_to_end(&mut raw)?;
    ensure!((1..=policy::RECEIPT_LIMIT).contains(&(raw.len() as u64)),
        "Invalid local QA receipt size");
    let inherited=std::env::var("REBIRTH_LOCAL_QA_RECEIPT_BLAKE3")
        .context("Start the dedicated QA core through its paired local launcher")?;
    ensure!(lower_hex(&inherited,64) && blake3::hash(&raw).to_hex().as_str()==inherited,
        "Local QA receipt differs from the one verified by the paired launcher");
    let expected=EXPECTED_PATHS.iter().map(|p|p.to_string()).collect::<Vec<_>>();
    let receipt=policy::parse_receipt(&raw,env!("VODKA_LOCAL_QA_ID"),&expected)?;
    ensure!(receipt.source_state_sha256==env!("VODKA_LOCAL_QA_SOURCE_STATE"),
        "Local QA receipt source state differs from the compiled engine");
    pins.push(receipt_file);
    let expected_shaders: BTreeSet<_>=expected.iter().filter(|p|p.starts_with("shader-replace/")).cloned().collect();
    ensure!(shader_inventory(&install)?==expected_shaders,"Local QA shader inventory differs from the reviewed build");
    for member in receipt.files {
        let path=install.join(&member.path);
        let mut file=pin_file(&path).with_context(||format!("Opening local QA member {}",member.path))?;
        ensure!(file.metadata()?.len()==member.size,"Local QA member size mismatch: {}",member.path);
        ensure!(sha256((&mut file).take(member.size+1))?==member.sha256,
            "Local QA member digest mismatch: {}",member.path);
        if matches!(member.path.as_str(),"vodka.exe"|"vodka-rebirth-launcher.exe") {
            file.seek(SeekFrom::Start(0))?;
            let mut bytes=Vec::new();
            (&mut file).take(member.size+1).read_to_end(&mut bytes)?;
            ensure!(bytes.len() as u64==member.size && marker_matches(&bytes,env!("VODKA_LOCAL_QA_ID")),
                "Local QA executable identity mismatch: {}",member.path);
        }
        pins.push(file);
    }
    // Detect additions since the first listing. Held member and directory
    // handles deny writes/replacement, not arbitrary creation of new names.
    ensure!(shader_inventory(&install)?==expected_shaders,"Local QA shader inventory changed");
    Ok(pins)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn marker_requires_exact_qa_and_dev_pair() {
        let id="qa-abcdef123456-20261225000000";
        let valid=format!("{}VODKA-REBIRTH-LOCAL-QA:{id};",crate::BUILD_ID);
        assert!(marker_matches(valid.as_bytes(),id));
        assert!(!marker_matches(valid.as_bytes(),"qa-abcdef123457-20261225000000"));
        assert!(!marker_matches(format!("VODKA-BUILD-ID:wrong;VODKA-REBIRTH-LOCAL-QA:{id};").as_bytes(),id));
        assert!(!marker_matches(crate::BUILD_ID.as_bytes(),id));
    }
}
