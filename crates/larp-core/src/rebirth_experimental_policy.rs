//! Exact installed experimental runtime admission. Shared by launcher
//! and public core. No DLL is executed here. The user's permission binds one
//! package to one authenticated build; mere import never grants permission.
use anyhow::{ensure, Context, Result};
use std::{fs::File, path::{Path, PathBuf}};

const CONSENT_FILE: &str = "experimental-runtime-consent.txt";
const STORAGE: &str = "install/dlss";
const SCHEMA: &str = "REBIRTH-EXPERIMENTAL-RUNTIME/1";
const OFF: &str = "off\n";
const MAX_APPROVAL: u64 = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lane { Latewarp, SignedNr, OpenNr }

impl Lane {
    pub fn parse(id: &str) -> Option<Self> {
        match id { "dlss-latewarp" => Some(Self::Latewarp), "dlss-nr" => Some(Self::SignedNr), "dlss-nr-compat" => Some(Self::OpenNr), _ => None }
    }

    pub fn id(self) -> &'static str {
        match self { Self::Latewarp => "dlss-latewarp", Self::SignedNr => "dlss-nr", Self::OpenNr=>"dlss-nr-compat" }
    }

    pub fn member(self) -> &'static str {
        match self { Self::Latewarp => "nvngx_latewarp.dll", Self::SignedNr | Self::OpenNr => "nvngx_dlssnr.dll" }
    }

    pub fn bytes(self) -> u64 {
        match self { Self::Latewarp => 931_952, Self::SignedNr => 266_424_944, Self::OpenNr=>276_162_560 }
    }

    pub fn sha256(self) -> &'static str {
        match self {
            Self::Latewarp => "4cd075c1602458f731480db39c8c84965fb15c36e77c5ecc3304a6c199a893d2",
            Self::SignedNr => "2bc19bc09a7b89dd44f73e2ac0108fcc586e2154bdd0830f242f4f040e28789f",
            Self::OpenNr => "cdfa6c1ec784867182164c7836f324f087b5c9f374d0c9fe46f54999feabf3ed",
        }
    }

    pub fn setting_key(self) -> &'static str {
        match self { Self::Latewarp => "frame_warp", Self::SignedNr | Self::OpenNr => "neural_rendering" }
    }
}

/// First public lane intentionally supports recognizable GeForce RTX names
/// only. Unknown/ambiguous hardware and an unknown driver are not evidence of
/// support. Actual runtime adapter and feature capability are checked again.
pub fn eligible_lane(lane: Lane, vendor: u32, name: &str, driver: Option<u32>) -> bool {
    if vendor != 0x10de || driver.is_none_or(|v| v == 0) { return false; }
    let upper = name.trim_end_matches('\0').to_ascii_uppercase();
    let words: Vec<_> = upper.split_ascii_whitespace().collect();
    let words = words.strip_prefix(&["NVIDIA"]).unwrap_or(&words);
    let ["GEFORCE", "RTX", model, tail @ ..] = words else { return false; };
    let digits = model.strip_suffix("TI").or_else(|| model.strip_suffix('D')).unwrap_or(model);
    let tail = match tail {
        [base @ .., "LAPTOP" | "MOBILE", "GPU"] | [base @ .., "LAPTOP" | "MOBILE"] => base,
        _ => tail,
    };
    if !matches!(tail, [] | ["TI" | "SUPER" | "D"] | ["TI", "SUPER"]) { return false; }
    let series = match digits.as_bytes() {
        [series @ b'2'..=b'5', b'0', b'1'..=b'9', b'0'..=b'9'] => *series,
        _ => return false,
    };
    match lane {
        // The source does not declare a universal Frame Warp driver floor.
        // The feature-15 NGX backend remains the final compatibility check.
        Lane::Latewarp => true,
        Lane::SignedNr => series == b'5' && driver.is_some_and(|v| v >= 61088),
        Lane::OpenNr => matches!(series,b'2'..=b'4') && driver.is_some_and(|v|v>=61088),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Approval { pub lane: Lane, pub build_id: String, pub sha256: String }

impl Approval {
    pub fn for_selection(build: &str, selection: &Selection) -> Result<Self> {
        ensure!(crate::rebirth_native_mod_policy::build_id_valid(build), "A paired Rebirth release is required");
        Ok(Self { lane: selection.lane, build_id: build.to_owned(), sha256: selection.lane.sha256().to_owned() })
    }

    pub fn matches(&self, build: &str, selection: &Selection) -> bool {
        crate::rebirth_native_mod_policy::build_id_valid(build) && self.build_id == build
            && self.lane == selection.lane && self.sha256 == selection.lane.sha256()
    }

    pub fn encode(&self) -> String {
        format!("{SCHEMA}\n{}\n{}\n{}\n", self.build_id, self.lane.id(), self.sha256)
    }

    pub fn decode(bytes: &[u8]) -> Result<Option<Self>> {
        if bytes == OFF.as_bytes() { return Ok(None); }
        ensure!(bytes.len() as u64 <= MAX_APPROVAL, "Invalid experimental runtime permission size");
        let text = std::str::from_utf8(bytes)?;
        let mut lines = text.split('\n');
        ensure!(lines.next() == Some(SCHEMA), "Invalid experimental runtime permission record");
        let build = lines.next().context("Missing experimental runtime permission build")?;
        let lane = Lane::parse(lines.next().context("Missing experimental runtime permission lane")?)
            .context("Unsupported experimental runtime permission lane")?;
        let sha = lines.next().context("Missing experimental runtime permission digest")?;
        ensure!(lines.next() == Some("") && lines.next().is_none()
            && crate::rebirth_native_mod_policy::build_id_valid(build) && sha == lane.sha256(),
            "Invalid experimental runtime permission record");
        Ok(Some(Self { lane, build_id: build.to_owned(), sha256: sha.to_owned() }))
    }
}

/// Holds the exact file and every ancestor; no reparse points, hard links,
/// write/delete sharing or foreign members. This is not a sandbox for native
/// code and does not control a vendor driver's internal model cache.
pub struct Selection {
    pub lane: Lane,
    path: PathBuf,
    file: File,
    _parents: Vec<File>,
}

impl Selection {
    pub fn path(&self) -> &Path { &self.path }
    pub fn file(&self) -> &File { &self.file }
}

#[cfg(windows)]
pub(crate) mod windows_files {
    use super::*;
    use crate::rebirth_native_mod_policy::windows_files::{check_plain_file, pe_x64_dll, pin_chain, pin_file};
    use std::{fs, io::{Read, Seek, SeekFrom, Write}, os::windows::fs::OpenOptionsExt};

    // Same Windows CNG SHA-256 approach as the existing NR model verifier.
    // Bounded streaming over the held file; no DLL load or memory-sized blob.
    pub(crate) fn sha256(mut source: impl Read) -> Result<String> {
        use std::ffi::c_void;
        use std::ptr::{null, null_mut};
        #[link(name = "bcrypt")]
        unsafe extern "system" {
            fn BCryptCreateHash(alg: *mut c_void, hash: *mut *mut c_void, object: *mut u8, object_len: u32,
                secret: *const u8, secret_len: u32, flags: u32) -> i32;
            fn BCryptHashData(hash: *mut c_void, input: *const u8, len: u32, flags: u32) -> i32;
            fn BCryptFinishHash(hash: *mut c_void, output: *mut u8, len: u32, flags: u32) -> i32;
            fn BCryptDestroyHash(hash: *mut c_void) -> i32;
        }
        struct Hash(*mut c_void);
        impl Drop for Hash {
            fn drop(&mut self) { unsafe { BCryptDestroyHash(self.0); } }
        }
        let mut raw = null_mut();
        // SAFETY: Windows 10+ documented SHA256 pseudo-handle and writable slot.
        ensure!(unsafe { BCryptCreateHash(65 as _, &mut raw, null_mut(), 0, null(), 0, 0) } >= 0 && !raw.is_null(),
            "Cannot initialize experimental SHA-256");
        let hash = Hash(raw);
        let mut buf = [0u8; 64 * 1024];
        loop {
            let len = source.read(&mut buf)?;
            if len == 0 { break; }
            // SAFETY: live hash and exact filled input range.
            ensure!(unsafe { BCryptHashData(hash.0, buf.as_ptr(), len as u32, 0) } >= 0,
                "Cannot hash experimental runtime");
        }
        let mut out = [0u8;32];
        // SAFETY: live hash and exactly 32 writable output bytes.
        ensure!(unsafe { BCryptFinishHash(hash.0, out.as_mut_ptr(), 32, 0) } >= 0, "Cannot finish experimental SHA-256");
        Ok(out.iter().map(|v| format!("{v:02x}")).collect())
    }

    // The original signed NVIDIA packages share the official DLSS directory.
    // All co-resident names are exact and plain; the launcher's inventory
    // check independently verifies the installed peer DLL content.
    fn exact_members(dir: &Path, lane: Lane) -> Result<(std::collections::BTreeSet<String>,Vec<File>)> {
        const KNOWN: &[&str]=&["nvngx_dlss.dll","nvngx_dlssd.dll",
            "nvngx_latewarp.dll","nvngx_dlssnr.dll",
            "NVIDIA-DLSS-310.9.16-LICENSE.txt","LICENSE.txt"];
        let mut names=std::collections::BTreeSet::new();
        let mut pins=Vec::new();
        for entry in fs::read_dir(dir)? {
            let entry=entry?;
            let name=entry.file_name().into_string()
                .map_err(|_|anyhow::anyhow!("Invalid installed DLSS member name"))?;
            let allowed=if lane==Lane::OpenNr {name==lane.member()}else{KNOWN.contains(&name.as_str())};
            ensure!(allowed && names.insert(name),"Unexpected member in the installed DLSS directory");
            pins.push(pin_file(&entry.path())?);
        }
        ensure!(names.contains(lane.member()),"Missing installed experimental runtime member");
        Ok((names,pins))
    }

    // Arbitrary expected bytes are a private fixture seam. Production always
    // uses the compile-time exact catalog in scan(), never caller-supplied pins.
    pub(super) fn scan_expected(base: &Path, lane: Lane, bytes: u64, digest: &str) -> Result<Selection> {
        // The unsigned compatibility model never shares the NGX search directory.
        let dir=base.join(if lane==Lane::OpenNr {"install/dlss-nr-compat"}else{STORAGE});
        let mut parents = pin_chain(&dir)?;
        let (names, peers)=exact_members(&dir,lane)?;
        parents.extend(peers);
        let path = dir.join(lane.member());
        let mut file = pin_file(&path)?;
        ensure!(file.metadata()?.len() == bytes, "Experimental runtime size mismatch");
        pe_x64_dll(&mut file, bytes)?;
        ensure!(sha256((&mut file).take(bytes+1))? == digest, "Experimental runtime SHA-256 mismatch");
        ensure!(file.metadata()?.len() == bytes, "Experimental runtime size changed");
        file.seek(SeekFrom::Start(0))?;
        let (current,_)=exact_members(&dir,lane)?;
        ensure!(current==names,"Installed DLSS directory changed during verification");
        Ok(Selection { lane, path, file, _parents: parents })
    }

    pub(super) fn read_approval(base: &Path) -> Result<Option<Approval>> {
        let _parents = pin_chain(base)?;
        let file = match pin_file(&base.join(CONSENT_FILE)) {
            Ok(file) => file,
            Err(e) if e.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind()==std::io::ErrorKind::NotFound) => return Ok(None),
            Err(e) => return Err(e),
        };
        let mut bytes = Vec::new();
        file.take(MAX_APPROVAL + 1).read_to_end(&mut bytes)?;
        Approval::decode(&bytes)
    }

    // Caller owns the install/operation lease. Never follow a reparse or
    // truncate an unrelated existing file. A torn record fails closed.
    pub(super) fn write_approval(base: &Path, approval: Option<&Approval>) -> Result<()> {
        let text = approval.map(Approval::encode).unwrap_or_else(|| OFF.to_owned());
        Approval::decode(text.as_bytes())?;
        let _parents = pin_chain(base)?;
        let path = base.join(CONSENT_FILE);
        let options = || {
            let mut options = File::options();
            options.read(true).write(true).share_mode(0).custom_flags(0x00200000);
            options
        };
        let mut file = match options().open(&path) {
            Ok(file) => {
                check_plain_file(&file)?;
                let mut old = Vec::new();
                (&file).take(MAX_APPROVAL + 1).read_to_end(&mut old)?;
                ensure!(old.len() as u64 <= MAX_APPROVAL, "Unexpected experimental permission file size");
                // Only explicit revocation may clear a bounded torn record
                // in this exact, exclusively opened consent file. Enabling
                // still requires a recognizable previous record.
                if approval.is_some() { Approval::decode(&old)?; }
                file
            }
            Err(e) if e.kind()==std::io::ErrorKind::NotFound && approval.is_none() => return Ok(()),
            Err(e) if e.kind()==std::io::ErrorKind::NotFound => options().create_new(true).open(&path)?,
            Err(e) => return Err(e.into()),
        };
        check_plain_file(&file)?;
        file.seek(SeekFrom::Start(0))?;
        file.set_len(0)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        Ok(())
    }
}

pub fn scan(base: &Path, lane: Lane) -> Result<Selection> {
    #[cfg(windows)]
    { windows_files::scan_expected(base, lane, lane.bytes(), lane.sha256()) }
    #[cfg(not(windows))]
    { let _ = (base,lane); anyhow::bail!("Experimental activation is available on Windows only") }
}

pub fn read_approval(base: &Path) -> Result<Option<Approval>> {
    #[cfg(windows)]
    { windows_files::read_approval(base) }
    #[cfg(not(windows))]
    { let _ = base; Ok(None) }
}

pub fn write_approval(base: &Path, approval: Option<&Approval>) -> Result<()> {
    #[cfg(windows)]
    { windows_files::write_approval(base, approval) }
    #[cfg(not(windows))]
    { let _ = base; ensure!(approval.is_none(), "Experimental activation is available on Windows only"); Ok(()) }
}

/// Local QA consent never reads or writes the public-release record.
pub fn read_qa_approval(base: &Path) -> Result<Option<Approval>> {
    read_approval(&base.join("local-qa"))
}
pub fn write_qa_approval(base: &Path, approval: Option<&Approval>) -> Result<()> {
    write_approval(&base.join("local-qa"), approval)
}

#[cfg(test)]
#[path = "rebirth_experimental_policy_tests.rs"]
mod tests;
