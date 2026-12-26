//! Explicit experimental downloads to inert storage only. No execution or
//! generic runtime URL can be supplied by IPC. Publisher release metadata and
//! the inherited, reviewed member SHA-256 pins identify exact bytes, not safety.
use super::*;
use super::super::official::{OpenedArchive, approved_release_asset_target};
use reqwest::header::LOCATION;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Artifact {
    id: &'static str,
    url: &'static str,
    sha256: &'static str,
    exact_bytes: u64,
    archive: bool,
}

// Exact versioned assets, sizes and digests verified against publisher release
// metadata. Signed NR comes from NVIDIA RTX Remix, not the community bundle.
// The unsigned openNR archive is used for the compatibility member alone.
const ARTIFACTS: &[Artifact] = &[
    Artifact { id: "dlss-latewarp", url: "https://github.com/skuza-oss/vodka-runtimes/releases/download/latewarp-310.7/nvngx_latewarp.dll",
        sha256: "4cd075c1602458f731480db39c8c84965fb15c36e77c5ecc3304a6c199a893d2", exact_bytes: 931_952, archive: false },
    Artifact { id: "dlss-nr", url: "https://github.com/NVIDIAGameWorks/rtx-remix/releases/download/remix-1.6.1/rtx-remix-for-x64-games-release-remix-1.6.1.zip",
        sha256: "7dd1d44492a609050e44b0e3581cec31135d1ed88b4a91123b4faae91955716a", exact_bytes: 557_087_446, archive: true },
    Artifact { id: "dlss-nr-compat", url: "https://github.com/ShyVortex/dlss-unlocked/releases/download/NR-v0.10.11/dlss-unlocked-standalone-NR-v0.10.11.zip",
        sha256: "ccdaeed76f8a1cf4247909b11635b79aa23a727012a7baf867c8b4796f7488e4", exact_bytes: 745_405_590, archive: true },
    Artifact { id: "dlss-int8", url: "https://github.com/sdli1995/dlssg_for_sm86/releases/download/0.4.3-bugfix2/dlssg-release-0.4.3-bugfix2-x64.zip",
        sha256: "032735c063d372d52961ca4583d449fa2f800be74d5d6373da3ee9b574bc0860", exact_bytes: 145_644_848, archive: true },
    Artifact { id: "mfg", url: "https://github.com/dashdogy/MFG-Unlocker/releases/download/v1.7.3/MFGUnlocker-v1.7.3.zip",
        sha256: "004a22747fd00aa0ea906b5d9a6f2f7ef35578631b7f3849da73cba811cd1222", exact_bytes: 5_365_303, archive: true },
];

fn artifact(id: &str) -> Result<&'static Artifact> {
    ensure!(allowed_id(id), "Unknown experimental component");
    ARTIFACTS.iter().find(|source| source.id == id).context("No reviewed experimental download")
}

fn download_members(package: &Package) -> Vec<DownloadSpec> {
    let mut members = specs(package);
    if package.id == "dlss-nr" {
        // The official release ZIP central directory lists the DLL at its root.
        // The publisher CRC manifest describes the installed runtime path, not this ZIP path.
        members[0].member.in_archive = "nvngx_dlssnr.dll";
    }
    members
}

fn approved_initial(source: &Artifact) -> Result<Url> {
    ensure!(ARTIFACTS.contains(source), "Unreviewed experimental asset");
    let url = Url::parse(source.url)?;
    ensure!(url.scheme() == "https" && url.host_str() == Some("github.com")
        && url.port().is_none() && url.username().is_empty() && url.password().is_none()
        && url.query().is_none() && url.fragment().is_none(), "Unreviewed experimental URL");
    Ok(url)
}

fn approved_redirect(source: &Artifact, origin: &Url, target: &Url) -> bool {
    approved_initial(source).is_ok_and(|approved| &approved == origin)
        && approved_release_asset_target(target)
}

fn fetch_http(app: &AppHandle, client: &Client, package: &Package, source: &Artifact,
    dir: &Path, batch: &InstallBatch) -> Result<HeldFile> {
    let origin = approved_initial(source)?;
    let problem = |error: reqwest::Error| anyhow::anyhow!("Could not download {}. {}", package.title, transfer_problem(&error));
    let transfer = async {
        let mut response = client.get(origin.clone()).timeout(batch.remaining()?).send().await.map_err(problem)?;
        ensure!(response.url() == &origin, "Unexpected experimental release endpoint");
        let expected = if matches!(response.status(), StatusCode::MOVED_PERMANENTLY | StatusCode::FOUND |
            StatusCode::SEE_OTHER | StatusCode::TEMPORARY_REDIRECT | StatusCode::PERMANENT_REDIRECT) {
            let target = response.headers().get(LOCATION).and_then(|value| value.to_str().ok())
                .and_then(|value| Url::parse(value).ok()).context("Invalid experimental release redirect")?;
            ensure!(approved_redirect(source, &origin, &target), "Unreviewed experimental release redirect");
            response = client.get(target.clone()).timeout(batch.remaining()?).send().await.map_err(problem)?;
            target
        } else { origin };
        ensure!(response.url() == &expected && response.status() == StatusCode::OK,
            "Unexpected experimental download response: HTTP {}", response.status().as_u16());
        ensure!(response.content_length().is_none_or(|bytes| bytes == source.exact_bytes),
            "Experimental asset has an unexpected download size");
        let mut staged = new_stage(dir)?;
        let mut bytes = 0u64;
        let mut last = Instant::now();
        progress(app, package, "Downloading experimental files", 0, Some(source.exact_bytes));
        while let Some(part) = response.chunk().await.map_err(problem)? {
            batch.remaining()?;
            bytes = bytes.checked_add(part.len() as u64).context("Experimental download size overflow")?;
            ensure!(bytes <= source.exact_bytes, "Experimental asset exceeds its pinned size");
            staged.file.write_all(&part)?;
            if last.elapsed() >= Duration::from_millis(100) {
                progress(app, package, "Downloading experimental files", bytes, Some(source.exact_bytes));
                last = Instant::now();
            }
        }
        ensure!(bytes == source.exact_bytes, "Incomplete experimental download");
        staged.file.sync_all()?;
        progress(app, package, "Verifying downloaded files", bytes, Some(source.exact_bytes));
        Ok(staged)
    };
    tauri::async_runtime::block_on(batch.cancel.run_until_cancelled(transfer)).context(InstallCancelled)?
}

// Fail before requesting a potentially large archive if the target contains
// an unknown entry or conflicting existing member. Recheck all paths and
// hashes again in the common publication path after the transfer.
fn check_existing(base: &Path, id: &str, files: &[DownloadSpec]) -> Result<()> {
    let dir = staged_dir(base, id);
    match fs::symlink_metadata(&dir) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
        Ok(_) => (),
    }
    let target = PinnedInstall::pin(&dir)?;
    exact_tree(target.root(), files, false).with_context(|| format!("Experimental storage contains an unexpected entry. Move or rename {} before retrying; Rebirth did not delete it.", target.root().display()))?;
    for spec in files {
        let path = target.root().join(relative_member(spec.member.name)?);
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
            Ok(_) => (),
        }
        let parent = PinnedInstall::pin(path.parent().context("Missing member directory")?)?;
        check_file(&mut open_read(&path)?, spec).context("Existing experimental file differs; nothing was overwritten")?;
        parent.recheck()?;
    }
    target.recheck()
}

// Fixture transport supplies bytes here. Real HTTP and tests share all size,
// hash, ZIP validation, inert staging and no-replace publication checks.
fn download_from(base: &Path, source: &Artifact, files: &[DownloadSpec], batch: &InstallBatch,
    fetch: impl FnOnce(&Path) -> Result<HeldFile>) -> Result<()> {
    ensure!(allowed_id(source.id) && !files.is_empty() && !batch.automatic,
        "Experimental components require an explicit download");
    expected_tree(files)?;
    let base_guard = PinnedInstall::pin(base)?;
    if state_at(base, source.id, files) == "matched" { return Ok(()); }
    check_existing(base, source.id, files)
        .with_context(|| format!("{}: checking existing inert files", source.id))?;
    batch.remaining()?;
    // Keep the downloaded archive outside the final package tree. A crash
    // during transfer cannot leave an unknown entry INSIDE the component.
    let storage = ensure_child(&base_guard, ROOT_NAME.as_ref())?;
    let mut held = fetch(storage.root())
        .with_context(|| format!("{}: downloading the pinned publisher asset", source.id))?;
    held.recheck(storage.root())
        .with_context(|| format!("{}: checking the held download", source.id))?;
    ensure!(held.file.metadata()?.len() == source.exact_bytes,
        "{}: experimental asset has an unexpected download size (expected {} bytes)", source.id, source.exact_bytes);
    if source.archive {
        // Exact complete archive SHA-256 is checked before ZipArchive parses
        // even the central directory. Extract only exact catalog members.
        let mut archive = OpenedArchive::open(held, storage.root(), source.sha256,
            source.exact_bytes, files, TOTAL_LIMIT)
            .with_context(|| format!("{}: verifying publisher archive SHA-256 and member inventory", source.id))?;
        publish_guarded(&base_guard, source.id, files, |spec, dir| {
            storage.recheck()?;
            archive.extract(spec, dir, batch)
                .with_context(|| format!("Extracting {}", spec.member.name))
        }).with_context(|| format!("{}: verifying and publishing inert members", source.id))?;
    } else {
        ensure!(files.len() == 1 && files[0].member.sha256.eq_ignore_ascii_case(source.sha256)
            && files[0].exact_bytes == Some(source.exact_bytes), "Unexpected direct experimental member");
        check_file(&mut held.file, &files[0])
            .with_context(|| format!("{}: verifying exact direct publisher asset", source.id))?;
        publish_guarded(&base_guard, source.id, files, |spec, dir| {
            batch.remaining()?;
            storage.recheck()?;
            held.recheck(storage.root())?;
            held.file.seek(SeekFrom::Start(0))?;
            let mut stage = new_stage(dir)?;
            let count = std::io::copy(&mut (&mut held.file).take(spec.max_bytes+1), &mut stage.file)?;
            ensure!(count == source.exact_bytes, "Incomplete experimental direct member");
            Ok(stage)
        }).with_context(|| format!("{}: verifying and publishing inert member", source.id))?;
    }
    Ok(())
}

pub(crate) fn download(app: &AppHandle, base: &Path, id: &str) -> Result<Vec<ExperimentalStatus>> {
    ensure!(base == crate::rebirth::root()?, "Only Rebirth's experimental storage is allowed");
    let source = artifact(id)?;
    let package = package(id)?;
    let files = download_members(package);
    let batch = InstallBatch::new(false);
    let client = Client::builder().https_only(true).no_proxy().redirect(Policy::none())
        .connect_timeout(Duration::from_secs(15)).read_timeout(Duration::from_secs(900))
        .user_agent("Vodka Rebirth Launcher/0.0.1").build()?;
    download_from(base, source, &files, &batch,
        |dir| fetch_http(app, &client, package, source, dir, &batch))?;
    list(base)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::cell::Cell;

    fn pin(bytes: &[u8]) -> &'static str {
        Box::leak(format!("{:x}", Sha256::digest(bytes)).into_boxed_str())
    }
    fn member(name: &'static str, path: &'static str, bytes: &[u8]) -> DownloadSpec {
        DownloadSpec { member: Member::new(name, path, pin(bytes)), url: "", max_bytes: 128, exact_bytes: Some(bytes.len() as u64) }
    }
    fn zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }
    fn fixture(bytes: &[u8], archive: bool) -> Artifact {
        Artifact { id: "mfg", url: "", sha256: pin(bytes), exact_bytes: bytes.len() as u64, archive }
    }
    fn held(dir: &Path, bytes: &[u8]) -> Result<HeldFile> {
        let mut file = new_stage(dir)?;
        file.file.write_all(bytes)?;
        file.file.sync_all()?;
        Ok(file)
    }

    #[test]
    fn exact_five_download_assets_and_only_approved_release_storage_redirect() {
        assert_eq!(ARTIFACTS.iter().map(|asset| asset.id).collect::<Vec<_>>(), IDS);
        assert!(artifact("agility").is_err() && artifact("../mfg").is_err());
        let target = Url::parse("https://release-assets.githubusercontent.com/github-production-release-asset/123/abc-123?token=bounded").unwrap();
        for source in ARTIFACTS {
            let origin = approved_initial(source).unwrap();
            assert!(approved_redirect(source, &origin, &target));
            assert!(!approved_redirect(source, &target, &target));
            for bad in ["http://release-assets.githubusercontent.com/github-production-release-asset/123/abc?token=1", "https://release-assets.githubusercontent.com.evil.test/github-production-release-asset/123/abc?token=1", "https://release-assets.githubusercontent.com/github-production-release-asset/123/abc", "https://release-assets.githubusercontent.com/github-production-release-asset/123/abc?token=1#fragment"] {
                assert!(!approved_redirect(source, &origin, &Url::parse(bad).unwrap()));
            }
            let mut altered = *source;
            altered.exact_bytes += 1;
            assert!(approved_initial(&altered).is_err());
        }
        let nr = download_members(package("dlss-nr").unwrap());
        assert_eq!(nr[0].member.in_archive, "nvngx_dlssnr.dll");
        let compat = download_members(package("dlss-nr-compat").unwrap());
        assert_eq!(compat[0].member.in_archive, "nvngx_dlssnr.dll");
        let int8 = download_members(package("dlss-int8").unwrap());
        assert_eq!(int8.len(), 9);
        assert_eq!(int8[0].member.in_archive, "version.dll");
        assert_eq!(int8[0].member.name, "dlssg_sm86.dll");
    }

    #[test]
    fn official_nr_root_member_is_extracted_and_nested_decoy_is_ignored() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let base = temp.path().join("base");
        fs::create_dir(&base)?;
        // Reproduce official archive layout with synthetic bytes, no vendor DLL.
        let bytes = zip_bytes(&[("nvngx_dlssnr.dll", b"official fixture"),
                                ("runtime/nvngx_dlssnr.dll", b"nested decoy")]);
        let mut source = fixture(&bytes, true);
        source.id = "dlss-nr";
        let mapping = download_members(package(source.id)?);
        let files = [member(mapping[0].member.name, mapping[0].member.in_archive, b"official fixture")];
        download_from(&base, &source, &files, &InstallBatch::new(false), |dir| held(dir, &bytes))?;
        let dest = staged_dir(&base, source.id);
        assert_eq!(fs::read(dest.join("nvngx_dlssnr.dll"))?, b"official fixture");
        assert!(!dest.join("runtime").exists());
        assert_eq!(state_at(&base, source.id, &files), "matched");
        Ok(())
    }
    #[test]
    fn verified_download_extracts_only_named_members_and_idempotent_click_never_fetches() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let base = temp.path().join("base");
        fs::create_dir(&base)?;
        let bytes = zip_bytes(&[("archive/version.dll",b"first"), ("extra.dll",b"ignore"), ("nested/second.dll",b"second")]);
        let source = fixture(&bytes, true);
        let files = [member("private.dll","archive/version.dll",b"first"), member("nested/second.dll","nested/second.dll",b"second")];
        let calls = Cell::new(0);
        let fetch = |dir: &Path| { calls.set(calls.get()+1); held(dir, &bytes) };
        download_from(&base,&source,&files,&InstallBatch::new(false),fetch)?;
        let dest = staged_dir(&base,source.id);
        assert_eq!(state_at(&base,source.id,&files),"matched");
        assert_eq!(fs::read(dest.join("private.dll"))?,b"first");
        assert_eq!(fs::read(dest.join("nested/second.dll"))?,b"second");
        assert!(!dest.join("archive").exists() && !dest.join("extra.dll").exists() && !base.join("install").exists());
        download_from(&base,&source,&files,&InstallBatch::new(false), fetch)?;
        assert_eq!(calls.get(),1);
        Ok(())
    }

    #[test]
    fn unverified_archive_or_selected_member_never_publishes_and_conflicts_never_fetch() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let base = temp.path().join("base");
        fs::create_dir(&base)?;
        let bytes = zip_bytes(&[("a.dll",b"first"),("b.dll",b"wrong")]);
        let files = [member("a.dll","a.dll",b"first"),member("b.dll","b.dll",b"right")];
        let mut source = fixture(&bytes,true);
        source.sha256 = pin(b"other archive");
        let error=download_from(&base,&source,&files,&InstallBatch::new(false),|dir|held(dir,&bytes)).unwrap_err();
        let diagnostic = format!("{error:#}");
        assert!(diagnostic.contains("mfg: verifying publisher archive SHA-256 and member inventory"));
        assert!(diagnostic.contains("SHA-256 mismatch"));
        let dest = staged_dir(&base, source.id);
        assert!(!dest.exists());
        source.sha256 = pin(&bytes);
        let error = download_from(&base,&source,&files,&InstallBatch::new(false),|dir|held(dir,&bytes)).unwrap_err();
        let diagnostic = format!("{error:#}");
        assert!(diagnostic.contains("mfg: verifying and publishing inert members") && diagnostic.contains("b.dll"));
        assert!(!dest.join("a.dll").exists() && !dest.join("b.dll").exists());
        fs::write(dest.join("a.dll"), b"keep")?;
        assert!(download_from(&base,&source,&files,&InstallBatch::new(false),|_|panic!("conflicting member must never request network")).is_err());
        assert_eq!(fs::read(dest.join("a.dll"))?,b"keep");
        Ok(())
    }

    #[test]
    fn direct_download_size_hash_and_manual_only_gate() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let base = temp.path().join("base");
        fs::create_dir(&base)?;
        let bytes = b"synthetic";
        let source = fixture(bytes,false);
        let files = [member("fixture.dll","",bytes)];
        assert!(download_from(&base,&source,&files,&InstallBatch::new(true),|_|panic!("no automatic download")).is_err());
        assert!(download_from(&base,&source,&files,&InstallBatch::new(false),|dir|held(dir,b"short")).is_err());
        assert!(download_from(&base,&source,&files,&InstallBatch::new(false),|dir|held(dir,b"different")).is_err());
        assert!(!staged_dir(&base,source.id).exists());
        download_from(&base,&source,&files,&InstallBatch::new(false),|dir|held(dir,bytes))?;
        assert_eq!(state_at(&base,source.id,&files),"matched");
        Ok(())
    }
}
