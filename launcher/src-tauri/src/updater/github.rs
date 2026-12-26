//! Only the owner's public GitHub release repository can supply update
//! metadata. The signing key must authenticate the manifest before the UI
//! offers any release. Never fetch a package as part of a check.
use super::{signed::*, *};
use reqwest::{StatusCode, blocking::Response, header, redirect};

const RELEASE_PAGE: &str = "https://github.com/otormund/Vodka-Rebirth/releases";
const RELEASE_API: &str = "https://api.github.com/repos/otormund/Vodka-Rebirth/releases";
const METADATA_LIMIT: u64 = 2 * 1024 * 1024;
const HISTORY_LIMIT: usize = 8;

#[derive(Clone, Copy, Debug)]
enum MetadataRequest<'a> { Latest, Tag(&'a str), History }

#[derive(Debug, Clone)]
struct Asset { name: String, url: Url, size: u64 }

#[derive(Debug, Clone)]
struct Release {
    tag: String,
    name: String,
    notes: String,
    archive: Asset,
    manifest: Asset,
    signature: Asset,
}

#[derive(Debug)]
pub(super) struct VerifiedRelease { release: Release, signed: VerifiedManifest, raw: Vec<u8>, sig: Vec<u8> }

fn metadata_url(request: MetadataRequest<'_>) -> Result<Url> {
    let suffix = match request {
        MetadataRequest::Latest => "/latest".to_owned(),
        MetadataRequest::Tag(tag) => { release_version(tag)?; format!("/tags/{tag}") }
        MetadataRequest::History => "?per_page=20&page=1".to_owned(),
    };
    Ok(Url::parse(&format!("{RELEASE_API}{suffix}"))?)
}

fn asset_url(tag: &str, name: &str) -> Result<Url> {
    release_version(tag)?;
    ensure!(matches!(name, ZIP_NAME | MANIFEST_NAME | SIGNATURE_NAME), "Unsupported release asset");
    Ok(Url::parse(&format!("{RELEASE_PAGE}/download/{tag}/{name}"))?)
}

fn initial_asset(url: &Url) -> bool {
    let prefix = format!("{RELEASE_PAGE}/download/");
    let Some((tag, name)) = url.as_str().strip_prefix(prefix.as_str()).and_then(|rest| rest.split_once('/')) else { return false; };
    asset_url(tag, name).is_ok_and(|expected| expected == *url)
}

fn allowed_asset_redirect(from: &Url, to: &Url) -> bool {
    // GitHub binds its storage URL to the original asset request. Accept one
    // HTTPS hop to the narrow storage shape, NOT an arbitrary CDN hostname
    // or metadata redirect. Signature/hash still authenticate served bytes.
    if !initial_asset(from) || to.scheme() != "https" || to.host_str() != Some("release-assets.githubusercontent.com")
        || to.port().is_some() || !to.username().is_empty() || to.password().is_some() || to.fragment().is_some()
        || !to.query().is_some_and(|q| !q.is_empty() && q.len() <= 8192) { return false; }
    let Some(mut path) = to.path_segments() else { return false; };
    match (path.next(), path.next(), path.next(), path.next()) {
        (Some("github-production-release-asset"), Some(repository), Some(object), None) => {
            !repository.is_empty() && repository.len() <= 20 && repository.bytes().all(|b| b.is_ascii_digit())
                && !object.is_empty() && object.len() <= 128 && object.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        }
        _ => false,
    }
}

#[derive(Deserialize)]
struct RawRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    name: Option<String>,
    body: Option<String>,
    html_url: String,
    assets: Vec<RawAsset>,
}

#[derive(Deserialize)]
struct RawAsset {
    name: String,
    size: u64,
    state: String,
    browser_download_url: String,
}

fn validated_release(raw: RawRelease, expected: Option<&str>) -> Result<Release> {
    let tag = &raw.tag_name;
    release_version(tag)?;
    ensure!(!raw.draft && !raw.prerelease && expected.is_none_or(|expected| tag == expected), "Expected an exact stable published Rebirth tag");
    ensure!(raw.html_url == format!("{RELEASE_PAGE}/tag/{tag}") && raw.assets.len() <= 64, "Unexpected release page or asset inventory");
    let asset = |name: &str, min: u64, max: u64| -> Result<Asset> {
        let mut found = raw.assets.iter().filter(|asset| asset.name.eq_ignore_ascii_case(name));
        let asset = found.next().with_context(|| format!("Release is missing {name}"))?;
        let url = asset_url(tag, name)?;
        ensure!(found.next().is_none() && asset.name == name && asset.state == "uploaded"
            && asset.browser_download_url == url.as_str() && (min..=max).contains(&asset.size), "Unexpected or ambiguous Rebirth release asset {name}");
        Ok(Asset { name: name.to_owned(), url, size: asset.size })
    };
    let archive = asset(ZIP_NAME, 1, MAX_RELEASE_ZIP)?;
    let manifest = asset(MANIFEST_NAME, 1, MANIFEST_LIMIT)?;
    let signature = asset(SIGNATURE_NAME, SIGNATURE_LEN, SIGNATURE_LEN)?;
    Ok(Release {
        name: raw.name.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| tag.clone()),
        notes: raw.body.unwrap_or_default(), tag: raw.tag_name, archive, manifest, signature,
    })
}

fn parse_release(raw: &[u8], expected: Option<&str>) -> Result<Release> {
    ensure!(raw.len() as u64 <= METADATA_LIMIT, "Release metadata exceeds size limit");
    validated_release(serde_json::from_slice(raw).context("Invalid GitHub release metadata")?, expected)
}

fn parse_history(raw: &[u8], current: &str) -> Result<Vec<Release>> {
    ensure!(raw.len() as u64 <= METADATA_LIMIT, "Release history exceeds size limit");
    let current = parse_semver(current).context("Invalid installed launcher version")?;
    let rows: Vec<RawRelease> = serde_json::from_slice(raw).context("Invalid GitHub release history")?;
    ensure!(rows.len() <= 20, "Release history exceeds requested page size");
    let mut tags = BTreeSet::new();
    let mut result = Vec::new();
    for row in rows {
        let Ok(version) = release_version(&row.tag_name) else { continue; };
        if row.draft || row.prerelease || version >= current { continue; }
        ensure!(tags.insert(row.tag_name.clone()), "Ambiguous duplicate Rebirth release tag");
        if let Ok(release) = validated_release(row, None) { result.push((version, release)); }
    }
    result.sort_by(|a, b| b.0.cmp(&a.0));
    Ok(result.into_iter().take(HISTORY_LIMIT).map(|(_, release)| release).collect())
}

fn metadata_status(status: StatusCode, request: MetadataRequest<'_>) -> Result<()> {
    if status == StatusCode::NOT_FOUND && matches!(request, MetadataRequest::Latest) {
        bail!("No published stable Vodka Rebirth release is available (HTTP 404)");
    }
    ensure!(status == StatusCode::OK, "GitHub release metadata returned HTTP {status}");
    Ok(())
}

fn verify_release(release: Release, key: &[u8; 32], mut fetch: impl FnMut(&Asset) -> Result<Vec<u8>>) -> Result<VerifiedRelease> {
    // Only small assets. Downloading the archive belongs to a subsequent
    // explicit, version-and-manifest-digest-bound installation request.
    let raw = fetch(&release.manifest)?;
    let sig = fetch(&release.signature)?;
    ensure!(raw.len() as u64 == release.manifest.size && sig.len() as u64 == release.signature.size, "Downloaded manifest or signature size differs from metadata");
    let signed = verify_manifest(&raw, &sig, key, &release.tag, release.archive.size)?;
    Ok(VerifiedRelease { release, signed, raw, sig })
}

fn confirmed(release: &VerifiedRelease, tag: &str, digest: &str) -> Result<()> {
    release_version(tag)?;
    ensure!(release.release.tag == tag && release.signed.tag() == tag && release.signed.digest() == digest, "Selected Rebirth manifest changed. Review the release again before installing.");
    Ok(())
}

impl VerifiedRelease {
    pub(super) fn info(&self) -> UpdateInfo {
        let release = &self.release;
        let latest_version = release.tag[1..].to_owned();
        UpdateInfo {
            current_version: CURRENT_VERSION.to_owned(), update_available: is_newer(CURRENT_VERSION, &latest_version), latest_version,
            release_name: release.name.clone(), notes: release.notes.clone(), release_url: format!("{RELEASE_PAGE}/tag/{}", release.tag),
            asset_url: Some(release.archive.url.to_string()), asset_size: Some(release.archive.size), checksums_url: None,
            source: "api.github.com".to_owned(),
            tag: Some(release.tag.clone()), manifest_sha256: Some(self.signed.digest().to_owned()),
        }
    }

    pub(super) fn manifest(&self) -> &VerifiedManifest { &self.signed }
}

struct Http { client: Client }

impl Http {
    fn new() -> Result<Self> {
        Ok(Self { client: Client::builder().https_only(true).redirect(redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10)).timeout(Duration::from_secs(30))
            .user_agent(format!("Vodka-Rebirth/{CURRENT_VERSION}")).build()? })
    }

    fn metadata(&self, request: MetadataRequest<'_>) -> Result<Vec<u8>> {
        let url = metadata_url(request)?;
        let response = retry_interrupted_get(|| self.client.get(url.clone())
            .header(header::ACCEPT, "application/vnd.github+json").header("X-GitHub-Api-Version", "2022-11-28").send())
            .map_err(reqwest::Error::without_url)?;
        metadata_status(response.status(), request)?;
        ensure!(response.url() == &url, "Unexpected release metadata endpoint");
        read_limited(response, METADATA_LIMIT)
    }

    fn asset_reply(&self, url: &Url, timeout: Duration) -> Result<download::AssetReply> {
        // Never include temporary signed CDN query parameters in errors/logs.
        let response = retry_interrupted_get(|| self.client.get(url.clone()).timeout(timeout).send())
            .map_err(reqwest::Error::without_url)?;
        let locations = response.headers().get_all(header::LOCATION).iter()
            .map(|value| value.to_str().map(str::to_owned).map_err(|_| anyhow!("Malformed release redirect header")))
            .collect::<Result<Vec<_>>>()?;
        Ok(download::AssetReply {
            url: response.url().clone(), status: response.status(), length: response.content_length(),
            locations, body: Box::new(response),
        })
    }

    fn small_asset(&self, asset: &Asset) -> Result<Vec<u8>> {
        download::fetch_asset_exact(asset, download::AssetKind::Authentication,
            |url| self.asset_reply(url, download::AUTH_TIMEOUT))
    }
}

fn read_limited(response: Response, limit: u64) -> Result<Vec<u8>> {
    ensure!(response.content_length().is_none_or(|n| n <= limit), "Release response exceeds size limit");
    let mut bytes = Vec::new();
    response.take(limit + 1).read_to_end(&mut bytes).map_err(|_| anyhow!("Could not read release response"))?;
    ensure!(bytes.len() as u64 <= limit, "Release response exceeds size limit");
    Ok(bytes)
}

// These checks are authorized independently from installation. With no
// reviewed key not even a metadata client is created; no archive is fetched.
pub(super) fn check_authenticated() -> Result<UpdateInfo> {
    let key = pinned_key()?;
    let http = Http::new()?;
    let release = parse_release(&http.metadata(MetadataRequest::Latest)?, None)?;
    Ok(verify_release(release, &key, |asset| http.small_asset(asset))?.info())
}

pub(super) fn previous_authenticated() -> Result<Vec<UpdateInfo>> {
    let key = pinned_key()?;
    let http = Http::new()?;
    let history = parse_history(&http.metadata(MetadataRequest::History)?, CURRENT_VERSION)?;
    history.into_iter().map(|release| Ok(verify_release(release, &key, |asset| http.small_asset(asset))?.info())).collect()
}

pub(super) fn confirm_authenticated(tag: &str, digest: &str) -> Result<VerifiedRelease> {
    let key = pinned_key()?;
    let http = Http::new()?;
    let release = parse_release(&http.metadata(MetadataRequest::Tag(tag))?, Some(tag))?;
    let authenticated = verify_release(release, &key, |asset| http.small_asset(asset))?;
    confirmed(&authenticated, tag, digest)?;
    Ok(authenticated)
}

#[allow(dead_code)]
#[path = "github_download.rs"]
pub(super) mod download;

#[cfg(test)]
#[path = "github_tests.rs"]
mod tests;
