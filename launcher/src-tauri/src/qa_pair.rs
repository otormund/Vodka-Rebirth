//! Explicit from-source developer QA trust path, never a signed release.
//! Local receipt integrity assumes the cooperating developer profile; it
//! is not publisher authentication or protection against a same-user attacker.
#[cfg(any(test,feature="rebirth-local-qa"))]
use anyhow::{ensure, Result};
#[cfg(any(test,feature="rebirth-local-qa"))]
const QA_PREFIX: &str = "VODKA-REBIRTH-LOCAL-QA:";
#[cfg(all(feature="rebirth-local-qa",not(debug_assertions)))]
compile_error!("Local QA launcher is Debug-only");

#[cfg(feature="rebirth-local-qa")]
#[path="../../../crates/larp-core/src/rebirth_local_qa_policy.rs"]
mod policy;

#[cfg(feature="rebirth-local-qa")]
mod enabled {
    use super::*;
    use sha2::{Digest,Sha256};
    use std::{collections::BTreeSet, fs::{self,File}, path::Path};
    const ID:&str=env!("VODKA_LOCAL_QA_ID");
    const CORE_SHA:&str=env!("VODKA_LOCAL_QA_CORE_SHA256");
    const SOURCE_STATE:&str=env!("VODKA_LOCAL_QA_SOURCE_STATE");
    const MAX_RECEIPT:u64=512*1024;

    pub(super) fn active()->bool {
        cfg!(debug_assertions) && env!("VODKA_BUILD_ID")=="dev" && valid_id(ID)
            && lowercase_hash(CORE_SHA) && lowercase_hash(SOURCE_STATE)
            && include_str!("updater/update-public-key.hex").trim().is_empty()
    }
    pub(super) fn activation_id()->&'static str {
        if active() { ID.strip_prefix("qa-").expect("validated QA ID") } else { env!("VODKA_BUILD_ID") }
    }
    pub(super) fn retain_marker(){
        std::hint::black_box(concat!("VODKA-REBIRTH-LOCAL-QA:",env!("VODKA_LOCAL_QA_ID"),";"));
    }

    fn expected_paths()->Vec<String> {
        let mut paths=vec!["vodka.exe".to_owned(),"vodka-rebirth-launcher.exe".to_owned()];
        paths.extend(crate::pcsetup::RELEASE_SHADERS.iter().copied().chain([crate::pcsetup::SHADOW_OD])
            .map(|s|format!("shader-replace/{s}")));
        paths.sort();
        paths
    }
    fn no_public_receipt(base:&Path)->Result<()> {
        let current=base.join("updates/current");
        crate::rebirth::check(&current)?;
        match fs::symlink_metadata(&current) {
            Err(e) if e.kind()==std::io::ErrorKind::NotFound => Ok(()),
            Err(e)=>Err(e.into()),
            Ok(_)=>anyhow::bail!("Local QA cannot use or replace a public installed receipt"),
        }
    }
    fn receipt(base:&Path)->Result<(Vec<u8>,File,policy::Receipt)> {
        ensure!(active() && base==crate::rebirth::root()?, "Local QA requires the explicit paired developer build");
        no_public_receipt(base)?;
        let path=base.join("local-qa/receipt.json");
        let (raw,pin)=crate::updater::qa_read_pinned_member(&path,MAX_RECEIPT)?;
        let receipt=policy::parse_receipt(&raw,ID,&expected_paths())?;
        ensure!(receipt.source_state_sha256==SOURCE_STATE,"Local QA receipt differs from the actual source build");
        let core=receipt.files.iter().find(|f|f.path=="vodka.exe")
            .ok_or_else(||anyhow::anyhow!("Missing local QA core receipt"))?;
        ensure!(core.sha256==CORE_SHA,"Local QA core differs from compile-time reviewed core hash");
        Ok((raw,pin,receipt))
    }
    fn shader_names(root:&Path)->Result<BTreeSet<String>> {
        let shader=root.join("shader-replace");
        crate::rebirth::check(&shader)?;
        let mut names=BTreeSet::new();
        for entry in fs::read_dir(&shader)? {
            let entry=entry?;
            let name=entry.file_name().into_string().map_err(|_|anyhow::anyhow!("Invalid QA shader filename"))?;
            if name=="nvidia-od" {
                let dir=entry.path();
                crate::rebirth::check(&dir)?;
                for member in fs::read_dir(dir)? {
                    let member=member?;
                    ensure!(member.file_type()?.is_file(),"Unexpected local QA shader entry");
                    let name=member.file_name().into_string().map_err(|_|anyhow::anyhow!("Invalid QA shader filename"))?;
                    ensure!(names.insert(format!("shader-replace/nvidia-od/{name}")),"Duplicate QA shader");
                }
            } else {
                ensure!(entry.file_type()?.is_file(),"Unexpected local QA shader entry");
                ensure!(names.insert(format!("shader-replace/{name}")),"Duplicate QA shader");
            }
        }
        Ok(names)
    }
    pub(super) fn pin_local_qa(base:&Path,core:&Path,launcher:&Path)->Result<Vec<File>> {
        let root=base.join("install");
        ensure!(core==root.join("vodka.exe") && launcher==root.join("vodka-rebirth-launcher.exe"),
            "Local QA requires its exact paired Rebirth installation");
        let (_raw,receipt_pin,record)=receipt(base)?;
        let expected_shaders:BTreeSet<_>=record.files.iter().filter(|f|f.path.starts_with("shader-replace/")).map(|f|f.path.clone()).collect();
        ensure!(shader_names(&root)?==expected_shaders,"Local QA shader inventory differs from the reviewed source build");
        let mut pins=vec![receipt_pin];
        for member in record.files {
            let (bytes,pin)=crate::updater::qa_read_pinned_member(&root.join(&member.path),member.size)?;
            ensure!(bytes.len() as u64==member.size && format!("{:x}",Sha256::digest(&bytes))==member.sha256,
                "Local QA member differs from reviewed build: {}",member.path);
            if member.path=="vodka.exe"||member.path=="vodka-rebirth-launcher.exe" {
                verify_qa_executable(&bytes,ID)?;
            }
            pins.push(pin);
        }
        ensure!(shader_names(&root)?==expected_shaders,"Local QA shader inventory changed during verification");
        Ok(pins)
    }
    pub(super) fn receipt_proof(base:&Path)->Result<String> {
        let (raw,_pin,_record)=receipt(base)?;
        Ok(blake3::hash(&raw).to_hex().to_string())
    }
}

pub(crate) fn active()->bool {
    #[cfg(feature="rebirth-local-qa")] { enabled::active() }
    #[cfg(not(feature="rebirth-local-qa"))] { false }
}
pub(crate) fn activation_id()->&'static str {
    #[cfg(feature="rebirth-local-qa")] { enabled::activation_id() }
    #[cfg(not(feature="rebirth-local-qa"))] { env!("VODKA_BUILD_ID") }
}
pub(crate) fn retain_marker() {
    #[cfg(feature="rebirth-local-qa")] enabled::retain_marker();
}
pub(crate) fn app_version()->String {
    if active(){format!("{} (Local QA)",crate::updater::CURRENT_VERSION)}
    else{crate::updater::CURRENT_VERSION.to_owned()}
}
#[cfg(feature="rebirth-local-qa")]
pub(crate) fn pin_local_qa(base:&std::path::Path,core:&std::path::Path,launcher:&std::path::Path)->Result<Vec<std::fs::File>> {
    enabled::pin_local_qa(base,core,launcher)
}
#[cfg(feature="rebirth-local-qa")]
pub(crate) fn receipt_proof(base:&std::path::Path)->Result<String>{enabled::receipt_proof(base)}

#[cfg(any(test,feature="rebirth-local-qa"))]
fn lowercase_hash(value:&str)->bool {
    value.len()==64 && value.bytes().all(|c|c.is_ascii_digit()||(b'a'..=b'f').contains(&c))
}
#[cfg(any(test,feature="rebirth-local-qa"))]
fn valid_id(id:&str)->bool {
    let Some((commit,time))=id.strip_prefix("qa-").and_then(|s|s.split_once('-')) else{return false};
    commit.len()==12 && commit.bytes().all(|c|c.is_ascii_digit()||(b'a'..=b'f').contains(&c))
        && time.len()==14 && time.bytes().all(|c|c.is_ascii_digit())
}
#[cfg(any(test,feature="rebirth-local-qa"))]
fn verify_qa_executable(bytes:&[u8],id:&str)->Result<()> {
    ensure!(valid_id(id)&&bytes.len()>=64&&bytes.starts_with(b"MZ"),"Invalid local QA executable");
    let offset=u32::from_le_bytes(bytes[60..64].try_into().unwrap()) as usize;
    ensure!(offset>=64&&offset.checked_add(26).is_some_and(|n|n<=bytes.len())&& &bytes[offset..offset+4]==b"PE\0\0",
        "Invalid local QA PE executable");
    let u16_at=|i|u16::from_le_bytes(bytes[i..i+2].try_into().unwrap());
    let optional=usize::from(u16_at(offset+20));
    ensure!(u16_at(offset+4)==0x8664&&u16_at(offset+6)!=0&&optional>=2
        &&offset.checked_add(24+optional).is_some_and(|n|n<=bytes.len())&&u16_at(offset+24)==0x20b,
        "Expected x64 local QA executable");
    ensure!(bytes.windows(b"app.otormund.vodkarebirth".len()).any(|w|w==b"app.otormund.vodkarebirth"),"Wrong local QA product");
    let qa_marker=format!("{QA_PREFIX}{id};");
    ensure!(bytes.windows(qa_marker.len()).any(|w|w==qa_marker.as_bytes()),"Missing exact local QA build marker");
    let qa_pattern=regex::bytes::Regex::new(r"VODKA-REBIRTH-LOCAL-QA:(qa-[0-9a-f]{12}-[0-9]{14});").unwrap();
    ensure!(qa_pattern.captures_iter(bytes).all(|m|m.get(1).is_some_and(|v|v.as_bytes()==id.as_bytes())),"Conflicting local QA marker");
    let release=regex::bytes::Regex::new(r"VODKA-BUILD-ID:[0-9A-Fa-f]{12}-[0-9]{14};").unwrap();
    ensure!(!release.is_match(bytes)&&bytes.windows(b"VODKA-BUILD-ID:dev;".len()).any(|w|w==b"VODKA-BUILD-ID:dev;"),
        "Local QA is not a public release executable");
    Ok(())
}

#[cfg(test)]
#[path="qa_pair_tests.rs"]
mod tests;
