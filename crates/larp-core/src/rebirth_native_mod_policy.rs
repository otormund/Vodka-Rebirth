//! Shared launcher/public-core policy for an explicit, local native mod opt-in.
//! Authenticates a user's selected file *identity*, not the authors of the
//! native code. A loaded DLL is not sandboxed. No library is loaded here.
use anyhow::{Context, Result, ensure};
use std::{fs::{self, File}, io::{Read, Seek, SeekFrom}, path::{Path, PathBuf}};

pub const CONSENT_FILE: &str = "native-mods-consent.txt";
pub const OFF: &str = "off\n";
const SCHEMA: &str = "REBIRTH-NATIVE-MODS/1";
const MAX_APPROVAL: u64 = 256;
const MAX_FILE: u64 = 128 * 1024 * 1024;
const MAX_TOTAL: u64 = 256 * 1024 * 1024;
const MAX_COUNT: usize = 256;
const MAX_DIRECTORY_ENTRIES: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Approval {
    pub build_id: String,
    pub inventory_digest: String,
}

pub fn build_id_valid(id: &str) -> bool {
    id.split_once('-').is_some_and(|(hash, date)| hash.len() == 12 && lower_hex(hash, 12)
        && date.len() == 14 && date.bytes().all(|c| c.is_ascii_digit()))
}

pub fn lower_hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

impl Approval {
    pub fn for_selection(build: &str, selection: &Selection) -> Result<Self> {
        ensure!(build_id_valid(build), "A paired Rebirth release is required for native mod permission");
        ensure!(!selection.entries.is_empty(), "No selected native mod files");
        Ok(Self { build_id: build.to_owned(), inventory_digest: selection.digest.clone() })
    }

    pub fn matches(&self, build: &str, selection: &Selection) -> bool {
        !selection.entries.is_empty() && build_id_valid(build) && self.build_id == build
            && self.inventory_digest == selection.digest
    }

    pub fn encode(&self) -> String {
        format!("{SCHEMA}\n{}\n{}\n", self.build_id, self.inventory_digest)
    }

    pub fn decode(bytes: &[u8]) -> Result<Option<Self>> {
        if bytes == OFF.as_bytes() { return Ok(None); }
        ensure!(bytes.len() as u64 <= MAX_APPROVAL, "Invalid native mod permission record");
        let text = std::str::from_utf8(bytes)?;
        let mut lines = text.split('\n');
        ensure!(lines.next() == Some(SCHEMA), "Invalid native mod permission record");
        let build = lines.next().context("Missing native mod permission build")?;
        let digest = lines.next().context("Missing native mod permission digest")?;
        ensure!(lines.next() == Some("") && lines.next().is_none() && build_id_valid(build) && lower_hex(digest, 64),
            "Invalid native mod permission record");
        Ok(Some(Self { build_id: build.to_owned(), inventory_digest: digest.to_owned() }))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModEntry {
    pub name: String,
    pub size: u64,
    pub blake3: String,
}

/// Keep the reviewed path and bytes held through the run. Selected files
/// share READ only, parent directories deny DELETE, and linked names fail.
pub struct Selection {
    pub digest: String,
    entries: Vec<ModEntry>,
    paths: Vec<PathBuf>,
    vise_proxy: Option<PathBuf>,
    vise_plugin_dir: Option<PathBuf>,
    _pins: Vec<File>,
}

impl Selection {
    pub fn entries(&self) -> &[ModEntry] { &self.entries }
    pub fn vise_proxy(&self) -> Option<&Path> { self.vise_proxy.as_deref() }

    /// Reread only the configured plugin path immediately before starting the
    /// root VISE proxy. Its INI, scripts and watch remain writable at runtime.
    pub fn recheck_vise_plugin_path(&self) -> Result<()> {
        #[cfg(windows)]
        if let (Some(proxy), Some(dir)) = (&self.vise_proxy, &self.vise_plugin_dir) {
            windows_files::recheck_vise_plugin_path(proxy, dir)?;
        }
        Ok(())
    }
    pub fn paths(&self) -> impl ExactSizeIterator<Item = &Path> { self.paths.iter().map(PathBuf::as_path) }
}

fn active_extension(name: &str) -> bool {
    Path::new(name).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("dll") || ext.eq_ignore_ascii_case("asi"))
}

fn safe_native_name(name: &str) -> bool {
    // Initial public lane: explicit, single-component ASCII names. Avoid
    // DOS aliases, alternate streams, known runtime DLLs and loader/proxy
    // hosts that can independently discover additional ASI/VISE plugins.
    if !active_extension(name) || name.len() > 128 || name.trim() != name
        || name.starts_with('.') || !name.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b' ' | b'.' | b'-' | b'_')) {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    let stem = lower.split('.').next().unwrap_or_default().trim_end();
    if stem.is_empty() || matches!(stem, "con" | "prn" | "aux" | "nul" | "conin$" | "conout$")
        || ["com", "lpt"].iter().any(|p| stem.strip_prefix(*p).is_some_and(|rest| rest.len() == 1 && rest.as_bytes()[0].is_ascii_digit())) {
        return false;
    }
    true
}

fn approved_name(name: &str) -> bool {
    if !safe_native_name(name) { return false; }
    let lower = name.to_ascii_lowercase();
    !["vise", "vicehook", "xinput", "dinput", "d3d", "dxgi", "winmm", "nvngx", "sl.",
        "libxess", "libxell", "amd_fidelityfx", "sdl3", "mfgunlocker", "kernel32", "ntdll", "user32",
        "version.dll", "winhttp.dll", "wininet.dll", "opengl32.dll", "vulkan-1.dll"]
        .iter().any(|prefix| lower.starts_with(prefix))
}

fn inventory_digest(entries: &[ModEntry], vise_plugin_dir: Option<&str>) -> String {
    let mut digest = blake3::Hasher::new();
    digest.update(b"VodkaRebirthNativeMods/v1\0");
    digest.update(&(entries.len() as u32).to_le_bytes());
    for item in entries {
        digest.update(&(item.name.len() as u32).to_le_bytes());
        digest.update(item.name.as_bytes());
        digest.update(&item.size.to_le_bytes());
        digest.update(item.blake3.as_bytes());
    }
    // Preserve the existing ordinary-mod digest exactly. An active VISE
    // session additionally identifies its selected relative plugin folder,
    // even if that folder has no native plugin files yet.
    if let Some(dir) = vise_plugin_dir {
        digest.update(b"\0VISE_PLUGIN_DIR/v1\0");
        digest.update(&(dir.len() as u32).to_le_bytes());
        digest.update(dir.as_bytes());
    }
    digest.finalize().to_hex().to_string()
}

#[cfg(windows)]
pub(crate) mod windows_files {
    use super::*;
    use std::os::windows::{ffi::OsStrExt, fs::{MetadataExt, OpenOptionsExt}, io::AsRawHandle};
    use std::path::{Component, Prefix};

    // Use Win32's fixed documented handle metadata layout, shared by both
    // executables without depending on their different Windows bindings.
    #[repr(C)]
    #[derive(Default)]
    struct FileInfo {
        attributes: u32, creation: [u32; 2], access: [u32; 2], write: [u32; 2],
        volume_serial: u32, size_high: u32, size_low: u32, links: u32,
        index_high: u32, index_low: u32,
    }
    const SHARE_READ: u32 = 1;
    const SHARE_WRITE: u32 = 2;
    const OPEN_REPARSE_POINT: u32 = 0x00200000;
    const BACKUP_SEMANTICS: u32 = 0x02000000;
    const READ_ATTRIBUTES: u32 = 0x80;
    const LIST_DIRECTORY: u32 = 1;
    const ATTR_REPARSE: u32 = 0x400;
    const ATTR_DIRECTORY: u32 = 0x10;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandle(handle: *mut std::ffi::c_void, out: *mut FileInfo) -> i32;
        fn GetDriveTypeW(root: *const u16) -> u32;
    }

    fn local(path: &Path) -> Result<()> {
        let mut parts = path.components();
        ensure!(matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
            && matches!(parts.next(), Some(Component::RootDir)), "Native mod permission requires a local absolute root");
        ensure!(parts.all(|p| matches!(p, Component::Normal(n) if n.to_str().is_some_and(|s| !s.ends_with(['.',' ']) && !s.contains([':', '~']) && !s.chars().any(char::is_control)))),
            "Unsafe native mod path component");
        let drive = path.ancestors().last().context("Missing drive root")?;
        let wide: Vec<u16> = drive.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: nul-terminated UTF-16 drive root. DRIVE_FIXED=3.
        ensure!(unsafe { GetDriveTypeW(wide.as_ptr()) } == 3, "Native mod permission requires a fixed local drive");
        Ok(())
    }

    fn pin_dir(path: &Path) -> Result<File> {
        let file = File::options().read(true).share_mode(SHARE_READ | SHARE_WRITE)
            .access_mode(READ_ATTRIBUTES | LIST_DIRECTORY)
            .custom_flags(OPEN_REPARSE_POINT | BACKUP_SEMANTICS).open(path)?;
        let meta = file.metadata()?;
        ensure!(meta.is_dir() && meta.file_attributes() & ATTR_REPARSE == 0, "Linked native mods directory");
        Ok(file)
    }

    pub(crate) fn pin_chain(path: &Path) -> Result<Vec<File>> {
        local(path)?;
        let chain: Vec<_> = path.ancestors().collect();
        chain.into_iter().rev().map(pin_dir).collect()
    }

    pub(crate) fn check_plain_file(file: &File) -> Result<()> {
        let mut info = FileInfo::default();
        // SAFETY: the live handle and repr(C) output buffer have the documented
        // BY_HANDLE_FILE_INFORMATION layout (13 DWORDs).
        ensure!(unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } != 0,
            "Could not inspect a native mod file");
        ensure!(info.links == 1 && info.attributes & (ATTR_REPARSE | ATTR_DIRECTORY) == 0,
            "Native mods must be plain, non-linked files");
        Ok(())
    }

    pub(crate) fn pin_file(path: &Path) -> Result<File> {
        let file = File::options().read(true).share_mode(SHARE_READ).custom_flags(OPEN_REPARSE_POINT).open(path)?;
        check_plain_file(&file)?;
        Ok(file)
    }

    pub(crate) fn pe_x64_dll(file: &mut File, size: u64) -> Result<()> {
        let mut dos = [0u8;64];
        file.read_exact(&mut dos)?;
        ensure!(&dos[..2] == b"MZ", "Expected a Windows x64 native mod DLL");
        let offset = u64::from(u32::from_le_bytes(dos[60..64].try_into().unwrap()));
        ensure!(offset >= 64 && offset + 26 <= size, "Invalid native mod PE header");
        file.seek(SeekFrom::Start(offset))?;
        let mut pe = [0u8;26];
        file.read_exact(&mut pe)?;
        let u16at = |at| u16::from_le_bytes([pe[at], pe[at+1]]);
        ensure!(&pe[..4] == b"PE\0\0" && u16at(4) == 0x8664 && u16at(6) != 0
            && u16at(20) >= 2 && offset + 24 + u64::from(u16at(20)) <= size
            && u16at(22) & 0x2000 != 0 && u16at(24) == 0x20b,
            "Expected a Windows x64 native mod DLL");
        file.seek(SeekFrom::Start(0))?;
        Ok(())
    }

    fn digest_file(file: &mut File, size: u64) -> Result<String> {
        let mut hasher = blake3::Hasher::new();
        let mut remaining = size;
        let mut buffer = [0u8;64*1024];
        while remaining != 0 {
            let want = remaining.min(buffer.len() as u64) as usize;
            file.read_exact(&mut buffer[..want])?;
            hasher.update(&buffer[..want]);
            remaining -= want as u64;
        }
        ensure!(file.read(&mut buffer[..1])? == 0, "Native mod size changed");
        Ok(hasher.finalize().to_hex().to_string())
    }

    const VISE_PROXY: &str = "xinput1_4.dll";
    const VISE_PROXY_NAMES: [&str; 3] = [VISE_PROXY, "xinput1_4.dll.off", "xinput1_4.dll.disabled"];
    const VISE_ROOT_NAMES: [&str; 3] = ["ViceHook.dll", "vise_core.dll", VISE_PROXY];
    const VISE_MANIFEST_LIMIT: u64 = 4 * 1024 * 1024;
    const VISE_INI_LIMIT: u64 = 256 * 1024;

    fn missing(error: &anyhow::Error) -> bool {
        error.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    }

    fn optional_file(path: &Path) -> Result<Option<File>> {
        match pin_file(path) {
            Ok(file) => Ok(Some(file)),
            Err(error) if missing(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn read_held(file: &mut File, limit: u64) -> Result<Vec<u8>> {
        let size = file.metadata()?.len();
        ensure!(size <= limit, "Oversized local VISE configuration or manifest");
        file.seek(SeekFrom::Start(0))?;
        let mut bytes = Vec::new();
        (&mut *file).take(limit + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 == size, "Local VISE file changed");
        file.seek(SeekFrom::Start(0))?;
        Ok(bytes)
    }

    fn valid_proxy(file: &mut File) -> Result<()> {
        let bytes = read_held(file, 16 * 1024 * 1024)?;
        let bootstrap = b"vise_core_bootstrap\0";
        let flag: Vec<u8> = "VISE_XINPUT_NO_BOOTSTRAP\0".encode_utf16().flat_map(u16::to_le_bytes).collect();
        ensure!(bytes.windows(bootstrap.len()).any(|w| w == bootstrap)
            && bytes.windows(flag.len()).any(|w| w == flag), "Cannot identify the local VISE xinput1_4 proxy");
        Ok(())
    }

    struct RootMember { name: &'static str, path: PathBuf, file: File, sha256: String }

    struct ViseBundle {
        active: bool,
        members: Vec<RootMember>,
        manifests: Vec<File>,
    }

    fn verify_vise_manifest(raw: &[u8], schema: &str, members: &[RootMember]) -> Result<()> {
        use serde_json::Value;
        let manifest: Value = serde_json::from_slice(raw).context("Invalid local VISE manifest")?;
        ensure!(manifest["schema"] == schema, "Unexpected VISE manifest format");
        let installed = if schema == "vise.installer_manifest.v1" {
            // Version labels are informational; the original installer
            // schema and exact claimed root member bytes establish identity.
            Some(manifest["installed_files"].as_array().context("Missing VISE installer file inventory")?)
        } else { None };
        for member in members {
            let expected = if let Some(installed) = installed {
                ensure!(installed.iter().filter(|p| p.as_str().is_some_and(|s| s.eq_ignore_ascii_case(member.name))).count() == 1,
                    "VISE installer does not uniquely claim {}", member.name);
                let hashes = manifest["file_hashes"].as_object().context("Missing VISE installer file hashes")?;
                let mut matching = hashes.iter().filter(|(name, _)| name.eq_ignore_ascii_case(member.name));
                let digest = matching.next().and_then(|(_, value)| value.as_str()).context("Missing VISE member hash")?;
                ensure!(matching.next().is_none(), "Ambiguous VISE member hash");
                digest
            } else {
                let files = manifest["files"].as_array().context("Missing VISE bundle file inventory")?;
                let mut matching = files.iter().filter(|row| row["path"].as_str().is_some_and(|s| s.eq_ignore_ascii_case(member.name)));
                let digest = matching.next().and_then(|row| row["sha256"].as_str()).context("Missing VISE member hash")?;
                ensure!(matching.next().is_none(), "Ambiguous VISE member hash");
                digest
            };
            ensure!(expected.len() == 64 && expected.bytes().all(|b| b.is_ascii_hexdigit())
                && expected.eq_ignore_ascii_case(&member.sha256), "VISE member differs from the local bundle manifest: {}", member.name);
        }
        Ok(())
    }

    /// Recognize only the complete original local root bundle. A disabled
    /// proxy retains the same bytes and manifest claim under its OFF name.
    fn vise_bundle(install: &Path) -> Result<Option<ViseBundle>> {
        let mut found = Vec::new();
        for name in VISE_PROXY_NAMES {
            let path = install.join(name);
            if let Some(file) = optional_file(&path)? { found.push((path, file)); }
        }
        ensure!(found.len() <= 1, "Multiple VISE xinput1_4 proxy variants");
        let hook = optional_file(&install.join(VISE_ROOT_NAMES[0]))?;
        let core = optional_file(&install.join(VISE_ROOT_NAMES[1]))?;
        if hook.is_none() && core.is_none() && found.is_empty() { return Ok(None); }
        let hook = hook.context("Incomplete VISE bundle: ViceHook.dll is missing")?;
        let core = core.context("Incomplete VISE bundle: vise_core.dll is missing")?;
        let (proxy_path, proxy) = found.pop().context("Incomplete VISE bundle: xinput1_4 proxy is missing")?;
        let active = proxy_path.file_name().is_some_and(|n| n.eq_ignore_ascii_case(VISE_PROXY));
        let mut members = Vec::new();
        for (name, path, mut file) in [
            (VISE_ROOT_NAMES[0], install.join(VISE_ROOT_NAMES[0]), hook),
            (VISE_ROOT_NAMES[1], install.join(VISE_ROOT_NAMES[1]), core),
            (VISE_ROOT_NAMES[2], proxy_path, proxy),
        ] {
            let size = file.metadata()?.len();
            ensure!((64..=MAX_FILE).contains(&size), "Unsupported VISE member size: {name}");
            pe_x64_dll(&mut file, size)?;
            if name == VISE_PROXY { valid_proxy(&mut file)?; }
            file.seek(SeekFrom::Start(0))?;
            let sha256 = crate::rebirth_experimental_policy::windows_files::sha256((&mut file).take(size + 1))?;
            file.seek(SeekFrom::Start(0))?;
            members.push(RootMember { name, path, file, sha256 });
        }
        let mut manifests = Vec::new();
        for (name, schema) in [
            (".vise-install-manifest.json", "vise.installer_manifest.v1"),
            (".vise-manage-manifest.json", "vise.manage-manifest.v1"),
            (".vise-stage-manifest.json", "vise.stage-manifest.v1"),
        ] {
            let Some(mut file) = optional_file(&install.join(name))? else { continue; };
            let raw = read_held(&mut file, VISE_MANIFEST_LIMIT)?;
            verify_vise_manifest(&raw, schema, &members)?;
            manifests.push(file);
        }
        ensure!(!manifests.is_empty(), "Local VISE bundle manifest is missing");
        Ok(Some(ViseBundle { active, members, manifests }))
    }

    pub(super) fn validate_vise_install(install: &Path) -> Result<bool> {
        let _parents = pin_chain(install)?;
        Ok(vise_bundle(install)?.is_some())
    }

    // Match the launcher's original vise.ini parser: BOM, ASCII case,
    // relative slash/backslash paths, inline comments and last assignment.
    fn relative_vise_dir(install: &Path, value: &str, plugin: bool) -> Result<PathBuf> {
        ensure!(!value.starts_with(['/', '\\']), "Expected a relative VISE folder");
        let mut result = install.to_owned();
        for part in value.split(['/', '\\']).filter(|s| !s.is_empty() && *s != ".") {
            let lower = part.to_ascii_lowercase();
            let stem = lower.split('.').next().unwrap_or_default().trim_end();
            ensure!(part != ".." && !part.ends_with(['.', ' '])
                && !part.contains([':', '*', '?', '"', '<', '>', '|', '~'])
                && !part.chars().any(char::is_control)
                && !matches!(stem, "con" | "prn" | "aux" | "nul" | "conin$" | "conout$")
                && !["com", "lpt"].iter().any(|p| stem.strip_prefix(*p).is_some_and(|s| matches!(s, "1"|"2"|"3"|"4"|"5"|"6"|"7"|"8"|"9"|"¹"|"²"|"³")))
                && !matches!(lower.as_str(), ".disabled" | "d3d12" | "dlss" | "dlss-nr-compat" | "dlss-int8" | "fsr" | "mfg" | "streamline" | "xess"
                    | "shader-replace" | "runtime" | "runtimes" | "system32" | "syswow64" | "winsxs"),
                "Unsafe VISE folder");
            ensure!(!(plugin && result == install && lower == "mods"), "VISE plugins cannot alias ordinary mods");
            result.push(part);
        }
        ensure!(result != install, "VISE needs a local subfolder");
        local(&result)?;
        Ok(result)
    }

    // Existing directory chain is checked root-out; absent optional plugin
    // folders are empty, not created by admission. Do not walk scripts.
    fn optional_dir_chain(path: &Path) -> Result<(Vec<File>, bool)> {
        local(path)?;
        let mut pins = Vec::new();
        for dir in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
            match pin_dir(dir) {
                Ok(file) => pins.push(file),
                Err(error) if missing(&error) => return Ok((pins, false)),
                Err(error) => return Err(error),
            }
        }
        Ok((pins, true))
    }

    fn vise_paths(install: &Path) -> Result<PathBuf> {
        let mut ini = optional_file(&install.join("vise.ini"))?;
        let raw = if let Some(file) = ini.as_mut() { read_held(file, VISE_INI_LIMIT)? } else { Vec::new() };
        let text = std::str::from_utf8(&raw).context("vise.ini is not UTF-8")?;
        ensure!(!text.contains('\0'), "Invalid NUL in vise.ini");
        let (mut plugins, mut scripts) = ("plugins", "scripts");
        for raw in text.trim_start_matches('\u{feff}').lines() {
            let line = raw.split([';', '#']).next().unwrap_or_default().trim_ascii();
            if line.is_empty() || line.starts_with('[') { continue; }
            let (key, value) = line.split_once('=').context("Expected key = value in vise.ini")?;
            let value = value.trim_ascii();
            match key.trim_ascii().to_ascii_lowercase().as_str() {
                "plugins_dir" => plugins = value,
                "scripts_dir" => scripts = value,
                "enable_luau_watch" => ensure!(matches!(value.to_ascii_lowercase().as_str(), "true" | "false" | "1" | "0"),
                    "Invalid enable_luau_watch in vise.ini"),
                _ => (),
            }
        }
        // Validate scripts path as in the original launcher, but never read
        // or retain its directory/files; scripts and watch stay mutable.
        let script_dir = relative_vise_dir(install, scripts, false)?;
        drop(optional_dir_chain(&script_dir)?);
        // Release the INI after validation. Pin only native members and the
        // configured plugin directory, not mutable VISE settings.
        Ok(relative_vise_dir(install, plugins, true)?)
    }

    pub(super) fn recheck_vise_plugin_path(proxy: &Path, expected: &Path) -> Result<()> {
        let install = proxy.parent().context("Missing VISE install directory")?;
        let actual = vise_paths(install)?;
        ensure!(actual == expected, "VISE plugin directory changed; review native mods again");
        Ok(())
    }

    fn native_candidates(dir: &Path, vise_plugins: bool) -> Result<Vec<String>> {
        let mut candidates = Vec::new();
        let mut names = std::collections::BTreeSet::new();
        for (index, entry) in fs::read_dir(dir)?.enumerate() {
            ensure!(index < MAX_DIRECTORY_ENTRIES, "Too many local native mod directory entries");
            let entry = entry?;
            let filename = entry.file_name();
            let Some(name) = filename.to_str() else {
                ensure!(!entry.path().extension().is_some_and(|e| e.eq_ignore_ascii_case("dll") || e.eq_ignore_ascii_case("asi")), "Invalid native mod filename");
                continue;
            };
            if !active_extension(name) { continue; }
            let known_host = !vise_plugins && name.eq_ignore_ascii_case("ViceHook.dll");
            let known_plugin = vise_plugins && safe_native_name(name) && name.to_ascii_lowercase().starts_with("vise-");
            ensure!(approved_name(name) || known_host || known_plugin, "Unreviewed or unsafe native mod filename: {name}");
            ensure!(names.insert(name.to_ascii_lowercase()), "Duplicate native mod filename: {name}");
            ensure!(candidates.len() < MAX_COUNT, "Too many selected native mods");
            candidates.push(name.to_owned());
        }
        candidates.sort_by_key(|name| name.to_ascii_lowercase());
        Ok(candidates)
    }

    fn add_entry(entries: &mut Vec<ModEntry>, pins: &mut Vec<File>, total: &mut u64, name: String, mut file: File) -> Result<()> {
        let size = file.metadata()?.len();
        ensure!(entries.len() < MAX_COUNT && (64..=MAX_FILE).contains(&size), "Unsupported native mod count or size: {name}");
        *total = total.checked_add(size).context("Native mod selection size overflow")?;
        ensure!(*total <= MAX_TOTAL, "Selected native mods exceed the supported size budget");
        pe_x64_dll(&mut file, size).with_context(|| format!("Inspecting native mod {name}"))?;
        let blake3 = digest_file(&mut file, size)?;
        entries.push(ModEntry { name, size, blake3 });
        pins.push(file);
        Ok(())
    }

    pub(super) fn scan(base: &Path) -> Result<Selection> {
        let install = base.join("install");
        let mut pins = pin_chain(&install)?;
        let mut entries = Vec::new();
        let mut paths = Vec::new();
        let mut vise_proxy = None;
        let mut vise_plugin_dir = None;
        let mut vise_path_key = None;
        let mut total = 0u64;
        let dir = install.join("mods");
        let guard = match pin_dir(&dir) {
            Ok(guard) => Some(guard),
            Err(error) if missing(&error) => None,
            Err(error) => return Err(error),
        };
        if let Some(guard) = guard {
            pins.push(guard);
            for name in native_candidates(&dir, false)? {
                let path = dir.join(&name);
                let file = pin_file(&path).with_context(|| format!("Inspecting native mod {name}"))?;
                add_entry(&mut entries, &mut pins, &mut total, name, file)?;
                paths.push(path);
            }
        }
        if let Some(bundle) = vise_bundle(&install)? {
            if bundle.active {
                ensure!(!paths.iter().any(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("ViceHook.dll"))),
                    "Both the root VISE bundle and a mods-folder ViceHook host are active");
                let plugins = vise_paths(&install)?;
                let relative = plugins.strip_prefix(&install)?.to_str().context("Invalid VISE plugin path")?.replace('\\', "/");
                vise_plugin_dir = Some(plugins.clone());
                vise_path_key = Some(relative.clone());
                pins.extend(bundle.manifests);
                // Distinct display/digest namespace: root files and VISE
                // managed plugins never appear in the direct ordinary paths.
                for member in bundle.members {
                    if member.name == VISE_PROXY { vise_proxy = Some(member.path); }
                    add_entry(&mut entries, &mut pins, &mut total, format!("VISE/{}", member.name), member.file)?;
                }
                let (parents, exists) = optional_dir_chain(&plugins)?;
                pins.extend(parents);
                if exists {

                    for name in native_candidates(&plugins, true)? {
                        let path = plugins.join(&name);
                        let file = pin_file(&path).with_context(|| format!("Inspecting VISE plugin {name}"))?;
                        add_entry(&mut entries, &mut pins, &mut total, format!("VISE/{relative}/{name}"), file)?;
                    }
                }
            }
        }
        Ok(Selection { digest: inventory_digest(&entries, vise_path_key.as_deref()), entries, paths, vise_proxy, vise_plugin_dir, _pins: pins })
    }

    pub(super) fn read_approval(base: &Path) -> Result<Option<Approval>> {
        let _pins = pin_chain(base)?;
        let path = base.join(CONSENT_FILE);
        let file = match pin_file(&path) {
            Ok(file) => file,
            Err(error) if error.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut bytes = Vec::new();
        file.take(MAX_APPROVAL + 1).read_to_end(&mut bytes)?;
        Approval::decode(&bytes)
    }

    // Never truncate an unverified pathname. The exact existing file is
    // opened with no sharing, checked by handle and only then replaced in
    // place. Interruption leaves either the old valid record or an invalid
    // record that cannot authorize a launch. The caller holds the install
    // and launcher operation locks; a missing OFF record needs no write.
    pub(super) fn write_approval(base: &Path, approval: Option<&Approval>) -> Result<()> {
        use std::io::Write;
        let _pins = pin_chain(base)?;
        let path = base.join(CONSENT_FILE);
        let options = || {
            let mut options = File::options();
            options.read(true).write(true).share_mode(0).custom_flags(OPEN_REPARSE_POINT);
            options
        };
        let mut file = match options().open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && approval.is_none() => return Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => options().create_new(true).open(&path)?,
            Err(error) => return Err(error.into()),
        };
        check_plain_file(&file)?;
        // A foreign/colliding large file is not ours to overwrite.
        ensure!(file.metadata()?.len() <= MAX_APPROVAL, "Unexpected native mod permission file size");
        let bytes = approval.map(Approval::encode).unwrap_or_else(|| OFF.to_owned());
        Approval::decode(bytes.as_bytes())?;
        file.set_len(0)?;
        file.write_all(bytes.as_bytes())?;
        file.sync_all()?;
        Ok(())
    }
}

/// Check the complete local VISE root bundle without executing any file.
/// Absence is false, partial/foreign/conflicting bundles are errors.
pub fn validate_vise_install(install: &Path) -> Result<bool> {
    #[cfg(windows)]
    { windows_files::validate_vise_install(install) }
    #[cfg(not(windows))]
    { let _ = install; Ok(false) }
}

pub fn scan(base: &Path) -> Result<Selection> {
    #[cfg(windows)]
    { windows_files::scan(base) }
    #[cfg(not(windows))]
    { let _ = base; anyhow::bail!("Native mod permission is available on Windows only") }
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
    { let _ = base; ensure!(approval.is_none(), "Native mod permission is available on Windows only"); Ok(()) }
}

#[cfg(test)]
#[path = "rebirth_native_mod_policy_tests.rs"]
mod tests;
