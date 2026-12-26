//! The Rebirth author's signature authenticates an exact release manifest.
//! The ZIP and its whole inventory must match it before any install action.
use super::*;
use std::collections::BTreeMap;

pub(super) const PRODUCT: &str = "app.otormund.vodkarebirth";
pub(super) const REPOSITORY: &str = "otormund/Vodka-Rebirth";
pub(super) const TARGET: &str = "x86_64-pc-windows-msvc";
pub(super) const ZIP_NAME: &str = "vodka-rebirth-win64.zip";
pub(super) const MANIFEST_NAME: &str = "rebirth-update.json";
pub(super) const SIGNATURE_NAME: &str = "rebirth-update.sig";
pub(super) const LAUNCHER_NAME: &str = "vodka-rebirth-launcher.exe";
pub(super) const MANIFEST_LIMIT: u64 = 512 * 1024;
pub(super) const SIGNATURE_LEN: u64 = 64;
const MAX_FILES: usize = 4096;
const REQUIRED: &[&str] = &[
    "vodka.exe", LAUNCHER_NAME, "LICENSE", "README.md", "CHANGELOG.md",
    "licenses/Archivo-OFL.txt", "licenses/D3D12MA-LICENSE.txt", "licenses/D3D12MA-NOTICES.txt",
    "licenses/NIS-LICENSE.txt", "licenses/VI-Ultrawide-CREDITS.txt",
];

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FileDigest {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    pub schema: u32,
    pub product: String,
    pub repository: String,
    pub target: String,
    pub tag: String,
    pub build_id: String,
    pub archive: FileDigest,
    pub files: Vec<FileDigest>,
}

#[derive(Debug)]
pub(super) struct VerifiedManifest {
    manifest: Manifest,
    sha256: String,
}

#[derive(Debug)]
pub(super) struct VerifiedArchive {
    files: BTreeMap<String, Vec<u8>>,
}

impl VerifiedManifest {
    pub(super) fn digest(&self) -> &str { &self.sha256 }
    pub(super) fn tag(&self) -> &str { &self.manifest.tag }
    pub(super) fn files(&self) -> &[FileDigest] { &self.manifest.files }
    pub(super) fn archive_size(&self) -> u64 { self.manifest.archive.size }
    pub(super) fn build_id(&self) -> &str { &self.manifest.build_id }
}

impl VerifiedArchive {
    pub(super) fn into_files(self) -> BTreeMap<String, Vec<u8>> { self.files }
}

pub(super) fn release_version(tag: &str) -> Result<SemVer> {
    let version = history::stable(tag).context("Expected a canonical stable Rebirth version tag")?;
    ensure!(
        version >= parse_semver("0.0.1").unwrap()
            && [version.major, version.minor, version.patch].iter().all(|&n| n <= u16::MAX as u64),
        "Unsupported Rebirth release version"
    );
    Ok(version)
}

pub(super) fn lowercase_hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

pub(super) fn build_id_valid(id: &str) -> bool {
    id.split_once('-').is_some_and(|(commit, time)|
        lowercase_hex(commit, 12) && time.len() == 14 && time.bytes().all(|c| c.is_ascii_digit()))
}

pub(super) fn trust_key(text: &str) -> Result<[u8; 32]> {
    // One pinned public key, not a setting, environment override or TOFU.
    let raw = text.strip_suffix("\r\n").or_else(|| text.strip_suffix('\n')).unwrap_or(text);
    ensure!(lowercase_hex(raw, 64), "No valid Vodka Rebirth update signing key is configured");
    let mut key = [0u8; 32];
    for (i, byte) in key.iter_mut().enumerate() { *byte = u8::from_str_radix(&raw[2 * i..2 * i + 2], 16)?; }
    ensure!(key != [0; 32], "No valid Vodka Rebirth update signing key is configured");
    Ok(key)
}

pub(super) fn pinned_key() -> Result<[u8; 32]> { trust_key(include_str!("update-public-key.hex")) }

fn digest(bytes: &[u8]) -> String { format!("{:x}", Sha256::digest(bytes)) }

fn allowed_file(path: &str) -> bool {
    if REQUIRED.contains(&path) { return true; }
    let Some(shader) = path.strip_prefix("shader-replace/") else { return false; };
    shader == crate::pcsetup::SHADOW_OD
        || (!shader.contains('/') && shader == shader.to_ascii_lowercase() && crate::pcsetup::release_shader_name(shader))
}

fn verify_inventory(manifest: &Manifest) -> Result<()> {
    ensure!((1..=MAX_FILES).contains(&manifest.files.len()), "Invalid release inventory count");
    let mut seen = BTreeSet::new();
    let mut total = 0u64;
    for file in &manifest.files {
        ensure!(allowed_file(&file.path) && seen.insert(file.path.as_str()), "Unlisted or duplicate release member");
        ensure!((1..=MAX_RELEASE_MEMBER).contains(&file.size) && lowercase_hex(&file.sha256, 64), "Invalid member digest or size");
        total = total.checked_add(file.size).context("Expanded release size overflow")?;
        ensure!(total <= MAX_RELEASE_ZIP, "Expanded release exceeds size limit");
    }
    ensure!(REQUIRED.iter().all(|path| seen.contains(path)), "Release inventory is missing a required file");
    ensure!(seen.iter().any(|path| path.starts_with("shader-replace/") && !path.starts_with("shader-replace/nvidia-od/") && path.ends_with(".dxil")), "Missing replacement shader pack");
    for path in &seen {
        if path.starts_with("shader-replace/") && !path.ends_with(".dxil") {
            let (stem, _) = path.rsplit_once('.').context("Invalid shader declaration")?;
            let dxil = format!("{stem}.dxil");
            ensure!(seen.contains(dxil.as_str()), "Orphaned replacement shader declaration");
        }
    }
    Ok(())
}

pub(super) fn verify_manifest(raw: &[u8], sig: &[u8], key: &[u8; 32], tag: &str, zip_size: u64) -> Result<VerifiedManifest> {
    verify_manifest_context(raw, sig, key, Some(tag), Some(zip_size))
}

// The verified installed receipt comes from the signed release, not an HTTP response.
// Its ZIP size is authenticated by the signature; there is no downloaded ZIP to compare here.
pub(super) fn verify_installed_manifest(raw: &[u8], sig: &[u8], key: &[u8; 32], tag: &str) -> Result<VerifiedManifest> {
    verify_manifest_context(raw, sig, key, Some(tag), None)
}

// The stable bootstrap may be a different release than the installed pair.
// Its current receipt must authenticate its own canonical signed tag; callers
// still verify the exact installed members under the installation leases.
pub(super) fn verify_current_receipt(raw: &[u8], sig: &[u8], key: &[u8;32]) -> Result<VerifiedManifest> {
    verify_manifest_context(raw, sig, key, None, None)
}

fn verify_manifest_context(raw: &[u8], sig: &[u8], key: &[u8; 32], tag: Option<&str>, zip_size: Option<u64>) -> Result<VerifiedManifest> {
    if let Some(tag) = tag { release_version(tag)?; }
    ensure!((1..=MANIFEST_LIMIT).contains(&(raw.len() as u64)) && sig.len() as u64 == SIGNATURE_LEN && *key != [0; 32], "Invalid release manifest/signature size or trust key");
    // Authenticate the literal bytes, including their formatting, before decoding.
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
        .verify(raw, sig).map_err(|_| anyhow!("Rebirth release signature is not trusted"))?;
    let manifest: Manifest = serde_json::from_slice(raw).context("Invalid signed release manifest")?;
    release_version(&manifest.tag)?;
    ensure!(manifest.schema == 1 && manifest.product == PRODUCT && manifest.repository == REPOSITORY
        && manifest.target == TARGET && tag.is_none_or(|expected| manifest.tag == expected) && build_id_valid(&manifest.build_id), "Signed manifest belongs to a different product, release or platform");
    ensure!(manifest.archive.path == ZIP_NAME && zip_size.is_none_or(|size| manifest.archive.size == size)
        && (1..=MAX_RELEASE_ZIP).contains(&manifest.archive.size) && lowercase_hex(&manifest.archive.sha256, 64), "Signed archive identity or size mismatch");
    verify_inventory(&manifest)?;
    Ok(VerifiedManifest { manifest, sha256: digest(raw) })
}

fn u16_at(bytes: &[u8], at: usize) -> u16 { u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap()) }
fn u32_at(bytes: &[u8], at: usize) -> u32 { u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) }

pub(super) fn pe_x64(bytes: &[u8]) -> bool {
    if !bytes.starts_with(b"MZ") || bytes.len() < 0x40 { return false; }
    let offset = u32_at(bytes, 0x3c) as usize;
    let Some(end) = offset.checked_add(26) else { return false; };
    if offset < 0x40 || end > bytes.len() || &bytes[offset..offset + 4] != b"PE\0\0" { return false; }
    let optional = usize::from(u16_at(bytes, offset + 20));
    u16_at(bytes, offset + 4) == 0x8664 && u16_at(bytes, offset + 6) != 0 && optional >= 2
        && offset.checked_add(24 + optional).is_some_and(|end| end <= bytes.len()) && u16_at(bytes, offset + 24) == 0x20b
}

pub(super) fn contains_product(bytes: &[u8]) -> bool {
    let wide: Vec<u8> = PRODUCT.encode_utf16().flat_map(u16::to_le_bytes).collect();
    bytes.windows(PRODUCT.len()).any(|w| w == PRODUCT.as_bytes()) || bytes.windows(wide.len()).any(|w| w == wide)
}

// Only a full QA identity is rejected. Release validation code may itself
// embed the prefix, so rejecting the prefix alone would reject real releases.
fn local_qa_build_marker(bytes: &[u8]) -> bool {
    const PREFIX: &[u8] = b"VODKA-REBIRTH-LOCAL-QA:qa-";
    bytes.windows(PREFIX.len() + 28).any(|window| {
        let id = &window[PREFIX.len()..];
        window.starts_with(PREFIX)
            && id[..12].iter().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
            && id[12] == b'-' && id[13..27].iter().all(u8::is_ascii_digit)
            && id[27] == b';'
    })
}
fn verify_binary_pair(manifest: &Manifest, core: &[u8], launcher: &[u8]) -> Result<()> {
    let stamp = format!("{};", manifest.build_id);
    for executable in [core, launcher] {
        ensure!(pe_x64(executable) && contains_product(executable), "Expected an x64 Rebirth executable");
        ensure!(!local_qa_build_marker(executable), "Local QA executable is not a public release artifact");
        ensure!(history::build_stamp(executable)? == stamp.as_bytes(), "Rebirth executable build stamp does not match signed release");
    }
    let version = release_version(&manifest.tag)?;
    let ms = (version.major as u32) << 16 | version.minor as u32;
    let ls = (version.patch as u32) << 16;
    let fixed: Vec<u8> = [0xfeef04bd, 0x10000, ms, ls, ms, ls].into_iter().flat_map(u32::to_le_bytes).collect();
    let resource_key = b"V\0S\0_\0V\0E\0R\0S\0I\0O\0N\0_\0I\0N\0F\0O\0\0\0\0\0";
    ensure!(launcher.iter().enumerate().any(|(i, &byte)| byte == 0xbd && launcher[..i].ends_with(resource_key) && launcher[i..].starts_with(&fixed)), "Launcher version resource does not match signed release");
    Ok(())
}

fn read_at(source: &mut (impl Read + Seek), offset: u64, bytes: &mut [u8]) -> Result<()> {
    source.seek(SeekFrom::Start(offset))?;
    source.read_exact(bytes)?;
    Ok(())
}

fn no_zip64_extra(mut extra: &[u8]) -> Result<()> {
    // A typed sequence of bounded extra fields (e.g. NTFS timestamps). The
    // distribution caps never need ZIP64, including per-member extensions.
    while !extra.is_empty() {
        ensure!(extra.len() >= 4, "Malformed ZIP extra field");
        let size = usize::from(u16_at(extra, 2));
        ensure!(u16_at(extra, 0) != 1 && size <= extra.len() - 4, "ZIP64 or malformed extra field");
        extra = &extra[4 + size..];
    }
    Ok(())
}

#[derive(Debug)]
struct RawMember {
    central: u64,
    local: u64,
    data: u64,
    end: u64,
    flags: u16,
    crc: u32,
    compressed: u32,
    expanded: u32,
}

// zip 4 indexes by filename, not central-directory row: duplicate names
// can disappear from ZipArchive::len(). Independently walk the exact raw
// single-disk directory and local headers so no alternate interpretation,
// hidden member, ZIP64 extension, path alias or appended archive can pass.
fn raw_directory(source: &mut (impl Read + Seek), size: u64, expected: &BTreeMap<&str, &FileDigest>) -> Result<(u64, BTreeMap<String, RawMember>)> {
    ensure!(size >= 22, "Short ZIP");
    let end = size - 22;
    let mut eocd = [0u8; 22];
    read_at(source, end, &mut eocd)?;
    ensure!(&eocd[..4] == b"PK\x05\x06" && u16_at(&eocd, 4) == 0 && u16_at(&eocd, 6) == 0 && u16_at(&eocd, 20) == 0, "ZIP must be single-disk, comment-free and have no trailing bytes");
    let count = usize::from(u16_at(&eocd, 10));
    ensure!(usize::from(u16_at(&eocd, 8)) == count && count == expected.len() && (1..=MAX_FILES).contains(&count), "Raw ZIP member count mismatch");
    let central = u64::from(u32_at(&eocd, 16));
    let central_size = u64::from(u32_at(&eocd, 12));
    ensure!(central > 0 && central_size >= 46 * count as u64 && central + central_size == end, "Malformed ZIP central directory");

    let mut entries = BTreeMap::new();
    let mut pos = central;
    for _ in 0..count {
        ensure!(pos + 46 <= end, "Truncated ZIP central member");
        let mut row = [0u8; 46]; read_at(source, pos, &mut row)?;
        ensure!(&row[..4] == b"PK\x01\x02", "Invalid ZIP central header");
        let flags = u16_at(&row, 8);
        let method = u16_at(&row, 10);
        // Stored or deflate, optional data descriptor and UTF-8 name only.
        ensure!(matches!(method, 0 | 8) && flags & !0x080e == 0 && (method == 8 || flags & 6 == 0), "Unsupported ZIP flags or compression");
        let crc = u32_at(&row, 16);
        let compressed = u32_at(&row, 20);
        let expanded = u32_at(&row, 24);
        let name_len = usize::from(u16_at(&row, 28));
        let extra_len = usize::from(u16_at(&row, 30));
        let local = u64::from(u32_at(&row, 42));
        ensure!(u16_at(&row, 32) == 0 && u16_at(&row, 34) == 0 && (1..=512).contains(&name_len) && extra_len <= 4096
            && compressed != u32::MAX && expanded != u32::MAX && local < central && (method != 0 || compressed == expanded), "Malformed or ZIP64 central member");
        let next = pos + 46 + name_len as u64 + extra_len as u64;
        ensure!(next <= end, "Truncated ZIP name or extra field");
        let mut name = vec![0; name_len]; read_at(source, pos + 46, &mut name)?;
        let name = String::from_utf8(name).context("Invalid ZIP filename encoding")?;
        let file = expected.get(name.as_str()).context("ZIP contains a member not in the signed inventory")?;
        ensure!(u64::from(expanded) == file.size && !entries.contains_key(&name), "ZIP member size or duplicate mismatch");
        let mut extra = vec![0; extra_len]; read_at(source, pos + 46 + name_len as u64, &mut extra)?; no_zip64_extra(&extra)?;

        ensure!(local + 30 <= central, "Truncated ZIP local header");
        let mut header = [0u8; 30]; read_at(source, local, &mut header)?;
        ensure!(&header[..4] == b"PK\x03\x04" && u16_at(&header, 6) == flags && u16_at(&header, 8) == method && usize::from(u16_at(&header, 26)) == name_len, "Local ZIP header differs from central directory");
        let values = [u32_at(&header, 14), u32_at(&header, 18), u32_at(&header, 22)];
        let want = [crc, compressed, expanded];
        ensure!(if flags & 8 == 0 { values == want } else { values.iter().zip(want).all(|(&n, w)| n == 0 || n == w) }, "Local ZIP member size or CRC mismatch");
        let local_extra = usize::from(u16_at(&header, 28));
        let data = local + 30 + name_len as u64 + local_extra as u64;
        let data_end = data + u64::from(compressed);
        ensure!(local_extra <= 4096 && data_end <= central, "Truncated ZIP member");
        let mut local_name = vec![0; name_len]; read_at(source, local + 30, &mut local_name)?;
        ensure!(local_name == name.as_bytes(), "Local and central ZIP names differ");
        let mut extra = vec![0; local_extra]; read_at(source, local + 30 + name_len as u64, &mut extra)?; no_zip64_extra(&extra)?;
        entries.insert(name, RawMember { central: pos, local, data, end: data_end, flags, crc, compressed, expanded });
        pos = next;
    }
    ensure!(pos == end && entries.len() == count, "Raw ZIP directory count or length mismatch");

    let mut local: Vec<_> = entries.values().collect(); local.sort_unstable_by_key(|member| member.local);
    ensure!(local[0].local == 0, "Unexpected ZIP prefix");
    for (i, member) in local.iter().enumerate() {
        let next = local.get(i + 1).map_or(central, |next| next.local);
        let gap = next.checked_sub(member.end).context("Overlapping ZIP members")?;
        if member.flags & 8 == 0 { ensure!(gap == 0, "Unlisted ZIP local bytes"); }
        else {
            // A streaming writer can place a 12-byte data descriptor, or
            // a 16-byte descriptor with the optional signature. No ZIP64.
            ensure!(matches!(gap, 12 | 16), "Invalid ZIP data descriptor length");
            let mut descriptor = [0u8; 16]; read_at(source, member.end, &mut descriptor[..gap as usize])?;
            let at = if gap == 16 { ensure!(&descriptor[..4] == b"PK\x07\x08", "Invalid ZIP data descriptor signature"); 4 } else { 0 };
            ensure!([u32_at(&descriptor, at), u32_at(&descriptor, at + 4), u32_at(&descriptor, at + 8)] == [member.crc, member.compressed, member.expanded], "ZIP data descriptor differs from central directory");
        }
    }
    Ok((central, entries))
}

pub(super) fn validate_archive<R: Read + Seek>(mut source: R, verified: &VerifiedManifest) -> Result<VerifiedArchive> {
    let manifest = &verified.manifest;
    source.seek(SeekFrom::Start(0))?;
    let mut hash = Sha256::new(); let mut buffer = [0u8; 64 * 1024]; let mut size = 0u64;
    let mut limited = (&mut source).take(manifest.archive.size + 1);
    loop { let n = limited.read(&mut buffer)?; if n == 0 { break; } size += n as u64; hash.update(&buffer[..n]); }
    ensure!(size == manifest.archive.size && format!("{:x}", hash.finalize()) == manifest.archive.sha256, "Archive differs from signed size or SHA-256");
    let expected: BTreeMap<_, _> = manifest.files.iter().map(|file| (file.path.as_str(), file)).collect();
    let (central, raw) = raw_directory(&mut source, size, &expected)?;
    source.seek(SeekFrom::Start(0))?;
    let mut archive = ZipArchive::new(source).context("Invalid release ZIP")?;
    ensure!(archive.len() == expected.len() && archive.central_directory_start() == central && archive.offset() == 0, "ZIP parser disagrees with raw inventory");
    let mut files = BTreeMap::new();
    for index in 0..archive.len() {
        let mut member = archive.by_index(index)?;
        let name = member.name().to_owned();
        let expected = expected.get(name.as_str()).context("Unexpected release member")?;
        let raw = raw.get(&name).context("ZIP parser changed a filename")?;
        ensure!(member.name_raw() == name.as_bytes() && member.header_start() == raw.local && member.data_start() == raw.data && member.central_header_start() == raw.central
            && !member.is_dir() && !member.is_symlink() && !member.encrypted() && member.unix_mode().is_none_or(|mode| matches!(mode & 0o170000, 0 | 0o100000))
            && member.size() == expected.size && member.compressed_size() == u64::from(raw.compressed), "Invalid or ambiguous ZIP member");
        let mut bytes = Vec::new(); member.by_ref().take(expected.size + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 == expected.size && digest(&bytes) == expected.sha256 && files.insert(name, bytes).is_none(), "ZIP member differs from signed inventory");
    }
    verify_binary_pair(manifest, &files["vodka.exe"], &files[LAUNCHER_NAME])?;
    Ok(VerifiedArchive { files })
}


impl VerifiedManifest {
    pub(super) fn verify_pair_bytes(&self, core: &[u8], launcher: &[u8]) -> Result<()> {
        verify_binary_pair(&self.manifest, core, launcher)
    }

    /// Verify the same bytes that are read, not a path-based build stamp alone.
    /// The caller holds the installation lease before launching any child.
    pub(super) fn verify_installed_members(&self, root: &Path, build: &str) -> Result<Vec<File>> {
        ensure!(self.manifest.build_id == build && build_id_valid(build), "The installed release belongs to a different launcher build");
        let mut core = None;
        let mut launcher = None;
        let mut pins = Vec::new();
        for member in &self.manifest.files {
            let path = root.join(&member.path);
            let (bytes, pin) = read_pinned_member(&path, member.size)?;
            pins.push(pin);
            ensure!(bytes.len() as u64 == member.size && digest(&bytes) == member.sha256,
                "Installed release member differs from signed inventory: {}", member.path);
            match member.path.as_str() {
                "vodka.exe" => core = Some(bytes),
                LAUNCHER_NAME => launcher = Some(bytes),
                _ => (),
            }
        }
        verify_binary_pair(&self.manifest, &core.context("Missing installed core")?, &launcher.context("Missing installed launcher")?)?;
        let shaders = root.join("shader-replace");
        let expected: BTreeSet<_> = self.manifest.files.iter()
            .filter_map(|f| f.path.strip_prefix("shader-replace/").map(str::to_owned)).collect();
        let mut actual = BTreeSet::new();
        for entry in fs::read_dir(&shaders)? {
            let entry = entry?;
            let name = entry.file_name().into_string().map_err(|_| anyhow!("Invalid shader member name"))?;
            if name == "nvidia-od" {
                crate::rebirth::check(&entry.path())?;
                for variant in fs::read_dir(entry.path())? {
                    let name = variant?.file_name().into_string().map_err(|_| anyhow!("Invalid shader variant name"))?;
                    actual.insert(format!("nvidia-od/{name}"));
                }
            } else { actual.insert(name); }
        }
        ensure!(actual == expected, "Installed shader pack contains missing or unlisted files");
        Ok(pins)
    }

    pub(super) fn matches_source_shader_inventory(&self) -> bool {
        let expected: BTreeSet<_> = crate::pcsetup::RELEASE_SHADERS.iter().copied()
            .chain([crate::pcsetup::SHADOW_OD]).collect();
        let actual: BTreeSet<_> = self.manifest.files.iter()
            .filter_map(|f| f.path.strip_prefix("shader-replace/")).collect();
        actual == expected
    }
}

pub(super) fn read_plain_member(path: &Path, max: u64) -> Result<Vec<u8>> {
    read_pinned_member(path, max).map(|(bytes, _)| bytes)
}

pub(super) fn read_pinned_member(path: &Path, max: u64) -> Result<(Vec<u8>, File)> {
    crate::rebirth::check(path)?;
    let meta = fs::symlink_metadata(path)?;
    ensure!(meta.is_file() && (1..=max).contains(&meta.len()), "Missing or invalid installed file: {}", path.display());
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1).custom_flags(0x00200000); // FILE_SHARE_READ + OPEN_REPARSE_POINT
    }
    let mut file = options.open(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::{Foundation::HANDLE, Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle}};
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: file remains open and info points to writable storage.
        unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info)?; }
        ensure!(info.nNumberOfLinks == 1 && info.dwFileAttributes & 0x400 == 0, "Linked installed release member");
    }
    let len = file.metadata()?.len();
    ensure!((1..=max).contains(&len), "Invalid installed member size");
    let mut bytes = Vec::new();
    (&mut file).take(max + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 == len, "Installed member changed during read");
    Ok((bytes, file))
}
#[cfg(test)]
#[path = "signed_tests.rs"]
mod tests;
