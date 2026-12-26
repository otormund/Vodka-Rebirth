//! Narrow explicit download-side bridge. No IPC, installation, launcher
//! startup, worker spawn, cache/state writes or arbitrary URL is exposed here.
//! The later worker independently reauthenticates these bytes under its leases.
use super::*;

pub(super) const AUTH_TIMEOUT: Duration = Duration::from_secs(30);
const ARCHIVE_TIMEOUT: Duration = Duration::from_secs(600);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::updater) enum Direction { Update }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AssetKind { Authentication, Archive }

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::updater) struct DownloadRequest { tag: String, manifest_sha256: String }

impl DownloadRequest {
    pub(in crate::updater) fn new(tag: &str, digest: &str) -> Result<Self> {
        let request = Self { tag: tag.into(), manifest_sha256: digest.into() };
        request.validate()?;
        Ok(request)
    }

    fn validate(&self) -> Result<()> {
        release_version(&self.tag)?;
        ensure!(lowercase_hex(&self.manifest_sha256, 64) && self.manifest_sha256.bytes().any(|b| b != b'0'),
            "Expected the exact authenticated Rebirth manifest SHA-256");
        Ok(())
    }
}

// Immutable evidence, never a caller-selected path/URL. It is only a
// transport handoff, not authority to replace files. The worker verifies the
// literal signed receipts and matching installed/candidate inventory again.
#[derive(Clone)]
pub(in crate::updater) struct ReceiptEvidence {
    tag: String,
    digest: String,
    zip_size: u64,
    raw: Vec<u8>,
    sig: Vec<u8>,
}
impl ReceiptEvidence {
    pub(in crate::updater) fn tag(&self) -> &str { &self.tag }
    pub(in crate::updater) fn digest(&self) -> &str { &self.digest }
    pub(in crate::updater) fn zip_size(&self) -> u64 { self.zip_size }
    pub(in crate::updater) fn raw(&self) -> &[u8] { &self.raw }
    pub(in crate::updater) fn signature(&self) -> &[u8] { &self.sig }
}
struct CurrentReceipt(ReceiptEvidence);

pub(in crate::updater) struct DownloadedPair { previous: ReceiptEvidence, candidate: ReceiptEvidence, zip: Vec<u8> }
impl DownloadedPair {
    pub(in crate::updater) fn previous(&self) -> &ReceiptEvidence { &self.previous }
    pub(in crate::updater) fn candidate(&self) -> &ReceiptEvidence { &self.candidate }
    pub(in crate::updater) fn zip(&self) -> &[u8] { &self.zip }
}

pub(super) struct AssetReply {
    pub(super) url: Url,
    pub(super) status: StatusCode,
    pub(super) length: Option<u64>,
    pub(super) locations: Vec<String>,
    pub(super) body: Box<dyn Read>,
}

// The same bounded redirect/body checks serve metadata authentication and
// explicit archive transfer. Selecting Archive is a separate native call;
// small-asset checks never accept the ZIP. Both the production HTTP client
// and the mock transport use this exact policy.
pub(super) fn fetch_asset_exact(asset: &Asset, kind: AssetKind,
        mut get: impl FnMut(&Url) -> Result<AssetReply>) -> Result<Vec<u8>> {
    let allowed = match (kind, asset.name.as_str()) {
        (AssetKind::Authentication, MANIFEST_NAME) => (1..=MANIFEST_LIMIT).contains(&asset.size),
        (AssetKind::Authentication, SIGNATURE_NAME) => asset.size == SIGNATURE_LEN,
        (AssetKind::Archive, ZIP_NAME) => (1..=MAX_RELEASE_ZIP).contains(&asset.size),
        _ => false,
    };
    ensure!(allowed && initial_asset(&asset.url)
        && asset.url.path().rsplit('/').next() == Some(asset.name.as_str()), "Unexpected or unapproved release asset");
    let mut expected = asset.url.clone();
    let mut response = get(&expected)?;
    ensure!(response.url == expected, "Unexpected release asset endpoint");
    if response.status.is_redirection() {
        ensure!(matches!(response.status, StatusCode::MOVED_PERMANENTLY | StatusCode::FOUND |
            StatusCode::SEE_OTHER | StatusCode::TEMPORARY_REDIRECT | StatusCode::PERMANENT_REDIRECT)
            && response.locations.len() == 1, "Unexpected or ambiguous release asset redirect");
        // Never include the potentially signed CDN query in errors or logs.
        let next = Url::parse(&response.locations[0]).map_err(|_| anyhow!("Invalid release asset redirect"))?;
        ensure!(allowed_asset_redirect(&expected, &next), "Refusing unexpected release asset redirect");
        expected = next;
        response = get(&expected)?;
    }
    ensure!(response.status == StatusCode::OK && response.url == expected,
        "Release asset returned unexpected endpoint or HTTP {}", response.status);
    ensure!(response.length.is_none_or(|length| length == asset.size),
        "Release asset content length differs from exact selected metadata");
    let limit = usize::try_from(asset.size)?.checked_add(1).context("Invalid release asset size")?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(limit).context("Not enough memory for the bounded release asset")?;
    response.body.take(asset.size + 1).read_to_end(&mut bytes)
        .map_err(|_| anyhow!("Could not read the exact release asset"))?;
    ensure!(bytes.len() as u64 == asset.size, "Release asset body differs from exact selected size");
    Ok(bytes)
}

fn absent(path: &Path, message: &str) -> Result<()> {
    crate::rebirth::check(path)?;
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Ok(_) => bail!("{message}"),
        Err(error) => Err(error).context(message.to_owned()),
    }
}

fn no_active(base: &Path) -> Result<()> {
    absent(&base.join("updates/v1/active"), "An update is already pending recovery; do not start another download")
}

fn authenticate_current_at(base: &Path, own_exe: &Path, key: &[u8; 32],
    tag: &str, build: &str) -> Result<CurrentReceipt> {
    no_active(base)?;
    let install = base.join("install");
    ensure!(own_exe == install.join(LAUNCHER_NAME), "Start the authenticated Rebirth launcher from its paired installation");
    crate::rebirth::check(&install)?;
    let current = base.join("updates/current");
    let (raw, raw_pin) = read_pinned_member(&current.join(MANIFEST_NAME), MANIFEST_LIMIT)
        .context("Missing or unreadable authenticated current release receipt")?;
    let (sig, sig_pin) = read_pinned_member(&current.join(SIGNATURE_NAME), SIGNATURE_LEN)?;
    let verified = verify_installed_manifest(&raw, &sig, key, tag)?;
    ensure!(verified.matches_source_shader_inventory(), "The current signed shader inventory is not this Rebirth release");
    let mut pins = verified.verify_installed_members(&install, build)?;
    pins.extend([raw_pin, sig_pin]);
    let evidence = ReceiptEvidence { tag: verified.tag().into(), digest: verified.digest().into(),
        zip_size: verified.archive_size(), raw, sig };
    // No install/file transaction or state creation during the download-only
    // bridge. The worker later pins and rechecks current ownership again.
    no_active(base)?;
    drop(pins);
    Ok(CurrentReceipt(evidence))
}

fn validate_forward(key: &[u8; 32], previous: &CurrentReceipt, request: &DownloadRequest,
        direction: Direction) -> Result<()> {
    request.validate()?;
    let current = &previous.0;
    // Do not treat a caller's old version/hash as authenticated even if it was
    // read from a local receipt. Reverify the exact literal old evidence.
    let verified = verify_manifest(&current.raw, &current.sig, key, &current.tag, current.zip_size)?;
    ensure!(verified.digest() == current.digest, "The current receipt identity changed");
    match direction {
        Direction::Update => ensure!(release_version(&request.tag)? > release_version(verified.tag())?,
            "Select an authenticated Rebirth release strictly newer than the installed version"),
    }
    Ok(())
}

fn acquire_exact(key: &[u8; 32], tag: &str, selected_digest: Option<&str>,
    metadata: impl FnOnce(MetadataRequest<'_>) -> Result<Vec<u8>>,
    mut fetch: impl FnMut(&Asset, AssetKind) -> Result<Vec<u8>>) -> Result<InitialDownload> {
    release_version(tag)?;
    ensure!(*key != [0;32], "No valid Vodka Rebirth update signing key is configured");
    let release = parse_release(&metadata(MetadataRequest::Tag(tag))?, Some(tag))?;
    let authenticated = verify_release(release, key, |asset| fetch(asset, AssetKind::Authentication))?;
    if let Some(digest) = selected_digest {
        confirmed(&authenticated, tag, digest)?;
    }
    // The only ZIP retrieval point. Exact tag, literal signed bytes and the
    // selected digest (or first-install helper's exact tag) have all verified.
    let zip = fetch(&authenticated.release.archive, AssetKind::Archive)?;
    ensure!(zip.len() as u64 == authenticated.release.archive.size, "ZIP size differs from authenticated release");
    // Validate complete archive digest, raw ZIP structure/duplicates, member
    // inventory, lengths/hash, architecture and exact paired build/version.
    validate_archive(std::io::Cursor::new(zip.as_slice()), authenticated.manifest())?;
    let candidate = ReceiptEvidence {
        tag: authenticated.release.tag,
        digest: authenticated.signed.digest().into(),
        zip_size: authenticated.signed.archive_size(),
        raw: authenticated.raw,
        sig: authenticated.sig,
    };
    Ok(InitialDownload { candidate, zip })
}

fn download_from(key: &[u8; 32], previous: &CurrentReceipt, request: &DownloadRequest,
    direction: Direction, metadata: impl FnOnce(MetadataRequest<'_>) -> Result<Vec<u8>>,
    fetch: impl FnMut(&Asset, AssetKind) -> Result<Vec<u8>>) -> Result<DownloadedPair> {
    validate_forward(key, previous, request, direction)?;
    let selected = acquire_exact(key, &request.tag, Some(&request.manifest_sha256), metadata, fetch)?;
    Ok(DownloadedPair { previous: previous.0.clone(), candidate: selected.candidate, zip: selected.zip })
}

// Only the explicit authenticated forward-update operation may call this;
// query/check/history/startup never download a forward-update archive.
pub(in crate::updater) fn download_selected(request: &DownloadRequest, direction: Direction) -> Result<DownloadedPair> {
    let key = pinned_key()?;
    #[cfg(not(windows))]
    { let _ = (request,direction,key); bail!("Rebirth download is available on Windows only") }
    #[cfg(windows)]
    {
        let base = crate::process::public_launch::actual_base()?;
        ensure!(crate::platform::fixed_drive(&base) && base == crate::rebirth::root()?,
            "Rebirth update requires the actual fixed-drive Windows user profile");
        let current = authenticate_current_at(&base,&std::env::current_exe()?,&key,
            concat!("v",env!("CARGO_PKG_VERSION")),env!("VODKA_BUILD_ID"))?;
        // Refuse malformed/same/older selections before even creating a client.
        validate_forward(&key,&current,request,direction)?;
        let http = Http::new()?;
        let result = download_from(&key,&current,request,direction,|request| http.metadata(request),
            |asset,kind| match kind {
                AssetKind::Authentication => http.small_asset(asset),
                AssetKind::Archive => fetch_asset_exact(asset,kind,|url| http.asset_reply(url,ARCHIVE_TIMEOUT)),
            })?;
        no_active(&base)?;
        Ok(result)
    }
}

// The first-install lane is distinct from an update. The caller must be the
// independently signed, fixed bootstrap and have obtained native explicit
// consent. It does not adopt a debug/legacy or unreceipted installation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::updater) enum InitialConsent { Confirmed, Declined }
pub(in crate::updater) struct InitialDownload { candidate: ReceiptEvidence, zip: Vec<u8> }
impl InitialDownload {
    pub(in crate::updater) fn candidate(&self) -> &ReceiptEvidence { &self.candidate }
    pub(in crate::updater) fn zip(&self) -> &[u8] { &self.zip }
}

const OCCUPIED_INITIAL_INSTALL: &str = "Rebirth install is occupied without a signed receipt. Preserve it and arrange explicit backup/migration of the install folder; no files were changed";

fn empty_initial_directory(path: &Path) -> Result<()> {
    crate::rebirth::check(path)?;
    ensure!(fs::symlink_metadata(path)?.is_dir() && fs::read_dir(path)?.next().transpose()?.is_none(),
        "{OCCUPIED_INITIAL_INSTALL}");
    Ok(())
}

// Read-only early check, repeated after transfer. The transaction engine
// checks this same narrow empty skeleton relative to its pinned directories
// under exclusive leases before any signed member is installed.
fn check_initial_destination(base: &Path) -> Result<()> {
    no_active(base)?;
    absent(&base.join("updates/current"), "An installed release receipt already exists; use its authenticated update path")?;
    let install = base.join("install");
    crate::rebirth::check(&install)?;
    let entries = match fs::read_dir(&install) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        crate::rebirth::check(&path)?;
        // Rollback may retain only these signed package parent directories.
        // Every such directory must be empty of content; unknown trees or
        // files, even within the known parents, are never adopted.
        match entry.file_name().to_str() {
            Some(".vodka-install.lock") => ensure!(fs::symlink_metadata(&path)?.is_file(), "{OCCUPIED_INITIAL_INSTALL}"),
            Some("licenses") => empty_initial_directory(&path)?,
            Some("shader-replace") => {
                ensure!(fs::symlink_metadata(&path)?.is_dir(), "{OCCUPIED_INITIAL_INSTALL}");
                for child in fs::read_dir(&path)? {
                    let child = child?;
                    ensure!(child.file_name() == "nvidia-od", "{OCCUPIED_INITIAL_INSTALL}");
                    empty_initial_directory(&child.path())?;
                }
            }
            _ => bail!("{OCCUPIED_INITIAL_INSTALL}"),
        }
    }
    Ok(())
}

fn download_initial_from(key: &[u8;32], descriptor_tag: &str, consent: InitialConsent,
    metadata: impl FnOnce(MetadataRequest<'_>) -> Result<Vec<u8>>,
    fetch: impl FnMut(&Asset,AssetKind) -> Result<Vec<u8>>) -> Result<InitialDownload> {
    ensure!(consent == InitialConsent::Confirmed, "Initial Rebirth installation was not confirmed");
    acquire_exact(key, descriptor_tag, None, metadata, fetch)
}

#[cfg(windows)]
pub(in crate::updater) fn download_initial_exact(helper: &crate::updater::signed_helper::PinnedHelper,
        consent: InitialConsent) -> Result<InitialDownload> {
    let key = pinned_key()?;
    ensure!(consent == InitialConsent::Confirmed, "Initial Rebirth installation was not confirmed");
    let base = crate::process::public_launch::actual_base()?;
    ensure!(crate::platform::fixed_drive(&base) && base == crate::rebirth::root()?,
        "Initial installation requires the actual fixed-drive Windows user profile");
    let expected=base.join("updates/bootstrap/v1").join(crate::updater::signed_helper::HELPER_NAME);
    ensure!(helper.path() == expected && std::env::current_exe()? == expected,
        "First-install download must be requested by the fixed authenticated bootstrap helper");
    check_initial_destination(&base)?;
    let tag = helper.descriptor().tag();
    release_version(tag)?;
    let http = Http::new()?;
    let result = download_initial_from(&key,tag,consent,|request| http.metadata(request),
        |asset,kind| match kind {
            AssetKind::Authentication => http.small_asset(asset),
            AssetKind::Archive => fetch_asset_exact(asset,kind,|url| http.asset_reply(url,ARCHIVE_TIMEOUT)),
        })?;
    check_initial_destination(&base)?;
    Ok(result)
}

#[cfg(test)]
#[path="github_download_tests.rs"]
mod tests;
