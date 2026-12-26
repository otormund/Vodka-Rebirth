//! Explicit, pinned vendor-only runtime installation. The original VODKA
//! catalog/download/import/bulk paths are not a source of install authority.
//! Keep the existing SR route independent; share only its held-file transaction.
use super::*;
use reqwest::header::LOCATION;

const MIB: u64 = 1024 * 1024;
const KIB: u64 = 1024;
const MAX_ARCHIVE_ENTRIES: usize = 32_768;

#[derive(Clone, Copy)]
struct ArchiveSpec {
    url: &'static str,
    sha256: &'static str,
    limit: u64,
}

struct OfficialRuntime {
    id: &'static str,
    folder: &'static str,
    archive: Option<ArchiveSpec>,
    files: &'static [DownloadSpec],
    total_limit: u64,
}

const fn archived(name: &'static str, path: &'static str, pin: &'static str, limit: u64) -> DownloadSpec {
    DownloadSpec { member: Member::new(name, path, pin), url: "", max_bytes: limit, exact_bytes: None }
}

const fn direct(name: &'static str, url: &'static str, pin: &'static str, limit: u64) -> DownloadSpec {
    DownloadSpec { member: Member::new(name, "", pin), url, max_bytes: limit, exact_bytes: None }
}

// Snapshot pins agree with scripts/get-runtimes.ps1. SDL, Intel and NVIDIA
// archive digests also match the publishers' versioned GitHub asset metadata.
// Retain license and notice files alongside the binaries: they are not all
// represented in the inherited status catalog. No unreviewed artifact may
// inherit authority simply by adding it to PACKAGES.
const OFFICIAL: &[OfficialRuntime] = &[
    OfficialRuntime {
        id: "agility", folder: "D3D12", total_limit: 48 * MIB,
        archive: Some(ArchiveSpec {
            url: "https://api.nuget.org/v3-flatcontainer/microsoft.direct3d.d3d12/1.620.2/microsoft.direct3d.d3d12.1.620.2.nupkg",
            sha256: "70489669c2bbeaf318b62d72b0ac3e753d521387bfc848c9763791c4e920bfcc",
            limit: 48 * MIB,
        }),
        files: &[
            archived("D3D12Core.dll", "build/native/bin/x64/D3D12Core.dll", "70a6d47d335b4a15180544c01a35b84474522a369dc582d85fe057313a3aeaa0", 48*MIB),
            archived("LICENSE.txt", "LICENSE.txt", "c30b054818f141f016901bbb6260069bed3bdb0ee30bbad52f389258ec1a50af", 128*KIB),
            archived("LICENSE-CODE.txt", "LICENSE-CODE.txt", "903df5512f7d02609fed0c780a9b704f5a3eeb6e4d84ebe42a29845c81899a3c", 128*KIB),
        ],
    },
    OfficialRuntime {
        id: "sdl", folder: "", total_limit: 8 * MIB,
        archive: Some(ArchiveSpec {
            url: "https://github.com/libsdl-org/SDL/releases/download/release-3.4.20/SDL3-3.4.20-win32-x64.zip",
            sha256: "368bed8b24e44ad9ea372990814f2343fcfb9e468abb7f8f4a3bc146c7304752",
            limit: 4 * MIB,
        }),
        files: &[
            archived("SDL3.dll", "SDL3.dll", "66844f10251cc1c10619ed5d8e4e3224f564900ee6d69ba87d63de782addae40", 8*MIB),
            archived("sdl3-license.txt", "LICENSE.txt", "1c040b8271b37e5076359f8fd54240e371114112924d2df81ef87c7d6a1dfdfd", 64*KIB),
        ],
    },
    OfficialRuntime {
        id: "dlss-rr", folder: "dlss", archive: None, total_limit: 65 * MIB,
        files: &[
            LICENSE,
            direct("nvngx_dlssd.dll", "https://raw.githubusercontent.com/NVIDIA/DLSS/9981c6350dc58c0ce21f024fd65e31e851c31689/lib/Windows_x86_64/rel/nvngx_dlssd.dll", "b49435ae346f227feafe7bbe937d88277ea0ee7323975ec06488f377fdb46cee", 64*MIB),
        ],
    },
    OfficialRuntime {
        id: "fsr", folder: "fsr", archive: None, total_limit: 130 * MIB,
        files: &[
            direct("LICENSE.md", "https://raw.githubusercontent.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/7539ae8b6568ad29ed78a753404351daf3b5cca7/Kits/FidelityFX/docs/license.md", "32357259b965d6a8001e9e508ba60eda6034027c5923a7d226ffbaff813c2bfb", 128*KIB),
            direct("amd_fidelityfx_loader_dx12.dll", "https://raw.githubusercontent.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/7539ae8b6568ad29ed78a753404351daf3b5cca7/Kits/FidelityFX/signedbin/amd_fidelityfx_loader_dx12.dll", "e2191d3c0828be45eb8affd4e3ec0378f2293adc345b772a7170edcf3b021ecb", 128*KIB),
            direct("amd_fidelityfx_upscaler_dx12.dll", "https://raw.githubusercontent.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/7539ae8b6568ad29ed78a753404351daf3b5cca7/Kits/FidelityFX/signedbin/amd_fidelityfx_upscaler_dx12.dll", "aad4fccccb29084a655f9a4f9f613bd22c8c03fb4a0f8840148cc6543b4ccace", 80*MIB),
            direct("amd_fidelityfx_framegeneration_dx12.dll", "https://raw.githubusercontent.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/7539ae8b6568ad29ed78a753404351daf3b5cca7/Kits/FidelityFX/signedbin/amd_fidelityfx_framegeneration_dx12.dll", "e6843252f58b0341a0d80f6a20bc0d840643ee95bc48c22cac08745344577bb6", 48*MIB),
        ],
    },
    OfficialRuntime {
        id: "xess", folder: "xess", total_limit: 192 * MIB,
        archive: Some(ArchiveSpec {
            url: "https://github.com/intel/xess/releases/download/v3.0.2/XeSS_SDK_3.0.2.zip",
            sha256: "88b8a373f30e33f3558a77a93e634f11b8132fc3047ea1a8edeead32b8471990",
            limit: 96 * MIB,
        }),
        files: &[
            archived("libxess.dll", "bin/libxess.dll", "251659dd84a3e84de67c886a4186e01f3eca49b00641906fe38bb6b807e5d5b7", 128*MIB),
            archived("libxess_fg.dll", "bin/libxess_fg.dll", "ec5e0c65e075570c6ede72618bb666d0be0c2e10b2ea9762c0fe8cb8e375ab27", 128*MIB),
            archived("libxell.dll", "bin/libxell.dll", "d2030dcd694fda8f2ec7e044b13e6db8f0b56d4ba9113a5efad334e3f3ded8c7", 32*MIB),
            archived("LICENSE.txt", "LICENSE.txt", "784be42c39a4a4d03cf85d88e15e59d75828fca773ce45b8dbfffbd7eaf208df", 128*KIB),
        ],
    },
    OfficialRuntime {
        id: "streamline", folder: "streamline", total_limit: 256 * MIB,
        archive: Some(ArchiveSpec {
            url: "https://github.com/NVIDIA-RTX/Streamline/releases/download/v2.14.16/streamline-sdk-v2.14.16.zip",
            sha256: "32041e51db0cab709a271b72a352281b690c2abbd669a827809401a5dd23956b",
            limit: 320 * MIB,
        }),
        files: &[
            archived("sl.interposer.dll", "bin/x64/sl.interposer.dll", "b1d7395aebd7b9722841d64dcf7433680020b6a8e421f851c16d5ba0c2182edf", 128*MIB),
            archived("sl.common.dll", "bin/x64/sl.common.dll", "38eea3b4209afc455636ea372b5933d65fcc13becec6c84d101dcfc4d8648f75", 128*MIB),
            archived("sl.dlss_g.dll", "bin/x64/sl.dlss_g.dll", "3ed9538df724993bea8a050195a6a78b9c8c8a566d5b05ade477aab3c390e90f", 128*MIB),
            archived("sl.reflex.dll", "bin/x64/sl.reflex.dll", "443577e869352436ff7ec8f4d9c90418d3e95368436ce219261e0f4f07a38122", 128*MIB),
            archived("sl.pcl.dll", "bin/x64/sl.pcl.dll", "5698c38e722318681f215c9fe68e45b9bedd51378acc699d8eee26e961e57770", 128*MIB),
            archived("nvngx_dlssg.dll", "bin/x64/nvngx_dlssg.dll", "8d59d49b36410dd6b62fef2503a5871d347415bd85d943fa0848563a95dd50c7", 128*MIB),
            archived("license.txt", "license.txt", "7b6f23e7d6f3ad6292f9308d2b42cdc3d82ae4e9b2abb55f230279d83bedd43d", 128*KIB),
            archived("3rd-party-licenses.md", "3rd-party-licenses.md", "cb251639994465f31d2178c16acedf1ff4f9cef1c370a09782ed36d4c86c1dca", 512*KIB),
            archived("nvngx_dlss.license.txt", "bin/x64/nvngx_dlss.license.txt", "3027f23ca5a46dd9cb8183fbd522983a86f64d7daac5982912bf9f214671f294", 128*KIB),
            archived("reflex.license.txt", "bin/x64/reflex.license.txt", "ebf83c07fb3b2939908c3795d887afde3161c89a28ba391724efc784ce1bdabe", 128*KIB),
        ],
    },
];

fn runtime(id: &str) -> Result<&'static OfficialRuntime> {
    OFFICIAL.iter().find(|spec| spec.id == id).context("Runtime is not an approved official manual download")
}

pub(crate) fn allowed_id(id: &str) -> bool {
    runtime(id).is_ok()
}

pub(super) fn member_specs(id: &str) -> Option<&'static [DownloadSpec]> {
    runtime(id).ok().map(|spec| spec.files)
}

fn approved_initial(url: &str) -> Result<Url> {
    ensure!(OFFICIAL.iter().any(|spec| {
        spec.archive.is_some_and(|archive| archive.url == url)
            || spec.archive.is_none() && spec.files.iter().any(|member| member.url == url)
    }), "Unreviewed official runtime URL");
    let parsed = Url::parse(url)?;
    ensure!(parsed.scheme() == "https" && parsed.port().is_none()
        && parsed.username().is_empty() && parsed.password().is_none()
        && parsed.query().is_none() && parsed.fragment().is_none()
        && matches!(parsed.host_str(), Some("raw.githubusercontent.com" | "api.nuget.org" | "github.com")),
        "Unreviewed official runtime URL");
    Ok(parsed)
}

fn approved_asset_redirect(origin: &Url, target: &Url) -> bool {
    // Only a versioned, hash-pinned GitHub release archive may make one hop
    // to GitHub's signed release storage route. Never follow raw or NuGet
    // redirects, arbitrary hosts or another chain of redirects.
    origin.host_str() == Some("github.com") && approved_initial(origin.as_str()).is_ok()
        && approved_release_asset_target(target)
}

// The caller must separately verify the initial URL against its own exact
// allowlist; this checks only the one permitted GitHub storage endpoint.
pub(super) fn approved_release_asset_target(target: &Url) -> bool {
    if target.scheme() != "https" || target.host_str() != Some("release-assets.githubusercontent.com")
        || target.port().is_some() || !target.username().is_empty() || target.password().is_some()
        || target.fragment().is_some() || !target.query().is_some_and(|q| !q.is_empty() && q.len() <= 8192) {
        return false;
    }
    let Some(mut path) = target.path_segments() else { return false; };
    match (path.next(), path.next(), path.next(), path.next()) {
        (Some("github-production-release-asset"), Some(repo), Some(object), None) => {
            !repo.is_empty() && repo.len() <= 20 && repo.bytes().all(|b| b.is_ascii_digit())
                && !object.is_empty() && object.len() <= 128
                && object.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        }
        _ => false,
    }
}

fn download_size(size: u64, limit: u64) -> bool { size > 0 && size <= limit }

fn fetch_http(app: &AppHandle, client: &Client, package: &Package, url: &str, name: &str,
    limit: u64, dir: &Path, batch: &InstallBatch) -> Result<HeldFile> {
    let origin = approved_initial(url)?;
    let problem = |error: reqwest::Error| anyhow::anyhow!("Could not download {}. {}", package.title, transfer_problem(&error));
    let transfer = async {
        let mut response = client.get(origin.clone()).timeout(batch.remaining()?).send().await.map_err(problem)?;
        ensure!(response.url() == &origin, "Unexpected official runtime endpoint");
        let expected = if matches!(response.status(), StatusCode::MOVED_PERMANENTLY | StatusCode::FOUND | StatusCode::SEE_OTHER | StatusCode::TEMPORARY_REDIRECT | StatusCode::PERMANENT_REDIRECT) {
            let target = response.headers().get(LOCATION).and_then(|value| value.to_str().ok())
                .and_then(|value| Url::parse(value).ok()).context("Invalid runtime release redirect")?;
            ensure!(approved_asset_redirect(&origin, &target), "Unreviewed runtime release redirect");
            response = client.get(target.clone()).timeout(batch.remaining()?).send().await.map_err(problem)?;
            target
        } else { origin };
        ensure!(response.url() == &expected && response.status() == StatusCode::OK,
            "Unexpected official runtime response: HTTP {}", response.status().as_u16());
        let total = response.content_length();
        ensure!(total.is_none_or(|size| download_size(size, limit)), "Runtime download exceeds its approved size limit");
        let mut staged = new_stage(dir)?;
        let mut bytes = 0u64;
        let mut last = Instant::now();
        progress(app, package, name, 0, total);
        while let Some(part) = response.chunk().await.map_err(problem)? {
            batch.remaining()?;
            bytes = bytes.checked_add(part.len() as u64).context("Runtime download size overflow")?;
            ensure!(bytes <= limit, "Runtime download exceeds its approved size limit");
            staged.file.write_all(&part)?;
            if last.elapsed() >= Duration::from_millis(100) {
                progress(app, package, name, bytes, total);
                last = Instant::now();
            }
        }
        ensure!(download_size(bytes, limit) && total.is_none_or(|size| size == bytes), "Incomplete or oversized runtime download");
        staged.file.sync_all()?;
        progress(app, package, "Verifying downloaded files", bytes, total);
        Ok(staged)
    };
    tauri::async_runtime::block_on(batch.cancel.run_until_cancelled(transfer)).context(InstallCancelled)?
}

// Check the EOCD count before ZipArchive parses the central directory. Its
// name index collapses exact duplicates, so compare the declared count with
// the parsed count as well. ZIP64/multi-disk packages are not needed by these
// bounded, reviewed assets; reject an ambiguous format, rather than guessing.
fn entry_count(file: &mut File) -> Result<usize> {
    let len = file.metadata()?.len();
    let n = len.min(65_557) as usize;
    let mut tail = vec![0; n];
    file.seek(SeekFrom::End(-(n as i64)))?;
    file.read_exact(&mut tail)?;
    let at = (0..=n.saturating_sub(22)).rev().find(|&i| {
        tail.get(i..i+4) == Some(&b"PK\x05\x06"[..]) && tail.get(i+20..i+22)
            .is_some_and(|s| i+22+u16::from_le_bytes([s[0],s[1]]) as usize == n)
    }).context("Missing or invalid runtime ZIP directory")?;
    let u16_at = |offset| u16::from_le_bytes([tail[at+offset], tail[at+offset+1]]);
    let disk = u16_at(4);
    let directory_disk = u16_at(6);
    let count = u16_at(10) as usize;
    ensure!(disk == 0 && directory_disk == 0 && u16_at(8) as usize == count
        && count > 0 && count <= MAX_ARCHIVE_ENTRIES, "Unsupported runtime ZIP entry count");
    Ok(count)
}

pub(super) struct OpenedArchive {
    // Hold the verified archive and its no-share-write handle until the last
    // member is staged. Cleanup uses that same handle, not an external path.
    _held: HeldFile,
    zip: ZipArchive<File>,
}

impl OpenedArchive {
    pub(super) fn open(mut held: HeldFile, dir: &Path, pin: &str, limit: u64,
        files: &[DownloadSpec], total_limit: u64) -> Result<Self> {
        held.recheck(dir)?;
        ensure!(download_size(held.file.metadata()?.len(), limit), "Invalid runtime archive size");
        held.file.seek(SeekFrom::Start(0))?;
        verify(&hash(&mut held.file, limit)?, pin, "the pinned runtime archive")?;
        let count = entry_count(&mut held.file)?;
        held.file.seek(SeekFrom::Start(0))?;
        let mut zip = ZipArchive::new(held.file.try_clone()?).context("Opening verified runtime archive")?;
        ensure!(zip.len() == count, "Ambiguous or duplicate runtime ZIP entries");
        let mut total = 0u64;
        for spec in files {
            let name = spec.member.in_archive;
            ensure!(zip.file_names().filter(|candidate| candidate.eq_ignore_ascii_case(name)).count() == 1,
                "Missing or ambiguous runtime archive member: {name}");
            let entry = zip.by_name(name).with_context(|| format!("Finding {name} in the approved archive"))?;
            ensure!(entry.is_file() && !entry.encrypted()
                && entry.unix_mode().is_none_or(|mode| matches!(mode & 0o170000, 0 | 0o100000))
                && entry.enclosed_name().is_some()
                && matches!(entry.compression(), zip::CompressionMethod::Stored | zip::CompressionMethod::Deflated),
                "Invalid runtime archive member: {name}");
            ensure!(valid_size(spec, entry.size()), "Runtime archive member size limit: {name}");
            total = total.checked_add(entry.size()).context("Runtime archive size overflow")?;
            ensure!(total <= total_limit, "Runtime archive members exceed package size limit");
        }
        Ok(Self { _held: held, zip })
    }

    // Extraction alone does not authorize publication. Both official and
    // experimental publication verify the staged member's exact SHA-256.
    pub(super) fn extract(&mut self, spec: &DownloadSpec, dir: &Path, batch: &InstallBatch) -> Result<HeldFile> {
        let mut entry = self.zip.by_name(spec.member.in_archive)?;
        let expected = entry.size();
        let mut staged = new_stage(dir)?;
        let mut buffer = [0u8; 64 * 1024];
        let mut bytes = 0u64;
        loop {
            batch.remaining()?;
            let n = entry.read(&mut buffer)?;
            if n == 0 { break; }
            bytes = bytes.checked_add(n as u64).context("Runtime member size overflow")?;
            ensure!(bytes <= expected && bytes <= spec.max_bytes, "Runtime member exceeds approved limit");
            staged.file.write_all(&buffer[..n])?;
        }
        ensure!(bytes == expected && valid_size(spec, bytes), "Incomplete runtime archive member");
        Ok(staged)
    }

    fn stage(&mut self, spec: &DownloadSpec, dir: &Path, batch: &InstallBatch) -> Result<HeldFile> {
        let mut staged = self.extract(spec, dir, batch)?;
        verify_staged(dir, spec, &mut staged)?;
        Ok(staged)
    }
}

// The same path/transaction routine is used for fixture-supplied bytes and
// the genuine transport. An archive is fetched lazily, exactly once, only
// if one or more of its pinned members need installation or repair.
fn install_from(
    pinned: &PinnedInstall, spec: &OfficialRuntime, batch: &InstallBatch,
    mut fetch: impl FnMut(&str, &str, u64, &Path, &InstallBatch) -> Result<HeldFile>,
    before_commit: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let mut archive = None;
    let mut direct_total = 0u64;
    install_guarded(pinned, spec.folder, spec.files, batch, |member, dir, batch| {
        if let Some(source) = spec.archive {
            if archive.is_none() {
                let held = fetch(source.url, "Downloading official archive", source.limit, dir, batch)?;
                archive = Some(OpenedArchive::open(held, dir, source.sha256, source.limit, spec.files, spec.total_limit)?);
            }
            archive.as_mut().context("Missing verified runtime archive")?.stage(member, dir, batch)
        } else {
            let file = fetch(member.url, member.member.name, member.max_bytes, dir, batch)?;
            direct_total = direct_total.checked_add(file.file.metadata()?.len()).context("Runtime package size overflow")?;
            ensure!(direct_total <= spec.total_limit, "Runtime package exceeds its approved size limit");
            Ok(file)
        }
    }, before_commit)
}

pub(crate) fn install(app: &AppHandle, pinned: &PinnedInstall, id: &str) -> Result<()> {
    let spec = runtime(id)?;
    let package = lookup(spec.id)?;
    let exe = pinned.root().join("vodka.exe");
    ensure_runner_stopped(&exe)?;
    let batch = InstallBatch::new(false);
    let client = Client::builder().https_only(true).no_proxy().redirect(Policy::none())
        .connect_timeout(Duration::from_secs(15)).read_timeout(Duration::from_secs(900))
        .user_agent("Vodka Rebirth Launcher/0.0.1").build()?;
    install_from(pinned, spec, &batch,
        |url, name, limit, dir, batch| fetch_http(app, &client, package, url, name, limit, dir, batch),
        || ensure_runner_stopped(&exe))
}

#[cfg(test)]
#[path = "rebirth_official_tests.rs"]
mod tests;
