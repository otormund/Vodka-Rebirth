//! Independent, purpose-specific trust envelope for the bootstrap/worker.
//! Schema v1 core release manifests never authorize a helper executable.
//! The installed helper is not self-updated implicitly. Its independently
//! signed descriptor is required by the bootstrap, health and forward handoff.
use super::{signed::*, *};

pub(super) const HELPER_NAME: &str = "vodka-rebirth-bootstrap.exe";
pub(super) const HELPER_MANIFEST: &str = "rebirth-bootstrap.json";
pub(super) const HELPER_SIGNATURE: &str = "rebirth-bootstrap.sig";
pub(super) const HELPER_PROTOCOL: u32 = 1;
pub(super) const HELPER_PROTOCOL_MARKER: &str = "VODKA-REBIRTH-BOOTSTRAP-PROTOCOL:1;";
pub(super) const HELPER_ENTRY_MARKER: &str = "VODKA-REBIRTH-BOOTSTRAP-ENTRY:1;";
pub(super) const HELPER_LIMIT: u64 = 64 * 1024 * 1024;
pub(super) const HELPER_MANIFEST_LIMIT: u64 = 16 * 1024;
const KIND: &str = "rebirth-bootstrap-helper";

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Descriptor {
    schema: u32,
    kind: String,
    product: String,
    repository: String,
    target: String,
    tag: String,
    build_id: String,
    protocol: u32,
    helper: FileDigest,
}

#[derive(Debug)]
pub(super) struct VerifiedHelper { descriptor: Descriptor, digest: String }

fn digest(bytes: &[u8]) -> String { format!("{:x}", Sha256::digest(bytes)) }

fn helper_marker_v1(bytes: &[u8], prefix: &[u8]) -> bool {
    let mut found = false;
    for (offset, word) in bytes.windows(prefix.len()).enumerate().filter(|(_, w)| *w == prefix) {
        let tail = &bytes[offset + word.len()..];
        let digits = tail.iter().take_while(|b| b.is_ascii_digit()).count();
        if digits != 0 && tail.get(digits) == Some(&b';') {
            if &tail[..digits] != b"1" { return false; }
            found = true;
        }
    }
    found
}

impl VerifiedHelper {
    pub(super) fn digest(&self) -> &str { &self.digest }
    pub(super) fn tag(&self) -> &str { &self.descriptor.tag }

    pub(super) fn verify_bytes(&self, bytes: &[u8]) -> Result<()> {
        ensure!(bytes.len() as u64 == self.descriptor.helper.size
            && digest(bytes) == self.descriptor.helper.sha256, "Bootstrap helper differs from signed size or SHA-256");
        ensure!(pe_x64(bytes) && contains_product(bytes), "Expected an x64 Rebirth bootstrap helper");
        let stamp = format!("{};", self.descriptor.build_id);
        ensure!(history::build_stamp(bytes)? == stamp.as_bytes(), "Bootstrap helper build stamp differs from signed descriptor");
        ensure!(helper_marker_v1(bytes, b"VODKA-REBIRTH-BOOTSTRAP-PROTOCOL:"), "Bootstrap helper protocol marker missing or conflicting");
        ensure!(helper_marker_v1(bytes, b"VODKA-REBIRTH-BOOTSTRAP-ENTRY:"), "Bootstrap helper entry marker missing or conflicting");
        Ok(())
    }
}

/// Authenticate literal bytes before deserialization. An initial release
/// lookup also binds the exact selected tag and GitHub helper asset size.
/// Later releases may continue using the originally authenticated protocol
/// 1 helper; its own signed tag is not falsely equated to the current pair.
pub(super) fn verify_descriptor(raw: &[u8], sig: &[u8], key: &[u8;32],
        expected_tag: Option<&str>, expected_size: Option<u64>) -> Result<VerifiedHelper> {
    ensure!((1..=HELPER_MANIFEST_LIMIT).contains(&(raw.len() as u64))
        && sig.len() as u64 == SIGNATURE_LEN && *key != [0;32], "Invalid bootstrap descriptor, signature size or trust key");
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
        .verify(raw, sig).map_err(|_| anyhow!("Rebirth bootstrap signature is not trusted"))?;
    let descriptor: Descriptor = serde_json::from_slice(raw).context("Invalid signed bootstrap descriptor")?;
    release_version(&descriptor.tag)?;
    ensure!(descriptor.schema == 1 && descriptor.kind == KIND
        && descriptor.product == PRODUCT && descriptor.repository == REPOSITORY
        && descriptor.target == TARGET && descriptor.protocol == HELPER_PROTOCOL
        && build_id_valid(&descriptor.build_id)
        && expected_tag.is_none_or(|tag| tag == descriptor.tag), "Signed bootstrap descriptor belongs to another product, release or protocol");
    ensure!(descriptor.helper.path == HELPER_NAME
        && (1..=HELPER_LIMIT).contains(&descriptor.helper.size)
        && expected_size.is_none_or(|size| size == descriptor.helper.size)
        && lowercase_hex(&descriptor.helper.sha256,64), "Invalid signed bootstrap helper identity, size or SHA-256");
    Ok(VerifiedHelper { descriptor, digest: digest(raw) })
}

#[derive(Debug)]
pub(super) struct PinnedHelper { path: PathBuf, descriptor: VerifiedHelper, _pins: Vec<File> }
impl PinnedHelper {
    pub(super) fn path(&self) -> &Path { &self.path }
    pub(super) fn descriptor(&self) -> &VerifiedHelper { &self.descriptor }
}

#[cfg(windows)]
fn verify_helper_at(base: &Path, key: &[u8;32]) -> Result<PinnedHelper> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows::Win32::Storage::FileSystem::{FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES,
        FILE_SHARE_READ, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT};
    let folder=base.join("updates/bootstrap/v1");
    crate::rebirth::check(&folder)?;
    // This directory is for read-only helper execution, not staging writes.
    // Hold its handle and deny write/delete access while identities are
    // verified. The eventual launcher/worker handoff must also hold the
    // verified install/ancestor lease and check the exact process identity.
    let directory=File::options().read(true)
        .access_mode((FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES).0)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(&folder).context("Cannot pin bootstrap helper directory")?;
    let meta=directory.metadata()?;
    ensure!(meta.is_dir() && meta.file_attributes() & 0x400 == 0, "Invalid bootstrap helper directory");
    let mut names=BTreeSet::new();
    for entry in fs::read_dir(&folder)? {
        let name=entry?.file_name().into_string().map_err(|_|anyhow!("Invalid bootstrap helper filename"))?;
        ensure!(matches!(name.as_str(),HELPER_NAME | HELPER_MANIFEST | HELPER_SIGNATURE)
            && names.insert(name), "Unexpected bootstrap helper directory member");
    }
    ensure!(names.len()==3, "Missing bootstrap helper file or signed descriptor");
    let (raw, raw_pin)=read_pinned_member(&folder.join(HELPER_MANIFEST),HELPER_MANIFEST_LIMIT)?;
    let (sig, sig_pin)=read_pinned_member(&folder.join(HELPER_SIGNATURE),SIGNATURE_LEN)?;
    let descriptor=verify_descriptor(&raw,&sig,key,None,None)?;
    let path=folder.join(HELPER_NAME);
    let (bytes, helper_pin)=read_pinned_member(&path,descriptor.descriptor.helper.size)?;
    descriptor.verify_bytes(&bytes)?;
    crate::rebirth::check(&folder)?;
    ensure!(same_file::Handle::from_file(directory.try_clone()?)? == same_file::Handle::from_path(&folder)?,
        "Bootstrap helper directory identity changed");
    ensure!(same_file::Handle::from_file(helper_pin.try_clone()?)? == same_file::Handle::from_path(&path)?,
        "Bootstrap helper executable identity changed");
    Ok(PinnedHelper { path, descriptor, _pins: vec![directory,raw_pin,sig_pin,helper_pin] })
}

#[cfg(not(windows))]
fn verify_helper_at(_: &Path, _: &[u8;32]) -> Result<PinnedHelper> { bail!("Rebirth bootstrap is Windows only") }

/// Caller must derive base from the actual Windows user, not an IPC or
/// portable install path. No process is created by verification.
pub(super) fn verify_installed_helper(base: &Path) -> Result<PinnedHelper> {
    let key=pinned_key()?;
    ensure!(base == crate::rebirth::root()?, "Bootstrap helper must use the Rebirth user root");
    verify_helper_at(base,&key)
}

#[cfg(test)]
#[path = "signed_helper_tests.rs"]
mod tests;
