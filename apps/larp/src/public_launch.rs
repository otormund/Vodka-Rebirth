//! Public Windows launch boundary. The ordinary launcher authenticates the
//! installed release and owns both inherited deny-share leases. This is not
//! an OS sandbox or a replacement for the isolated internal playtest gate.
use super::{Command, Unimplemented};
use anyhow::{Context, Result, ensure};
use std::path::{Path, PathBuf};
#[cfg(windows)]
#[path = "../../../crates/larp-core/src/rebirth_update_start_policy.rs"]
mod update_start_policy;
#[cfg(windows)]
#[path = "../../../crates/larp-core/src/rebirth_community_policy.rs"]
mod community_policy;

pub(crate) struct Authorization {
    pub(crate) original: Option<Vec<u8>>,
    #[cfg(windows)]
    ultrawide:Option<crate::mods::PublicUltrawide>,
    #[cfg(windows)]
    native_mods: Option<windows_policy::AuthorizedNativeMods>,
    #[cfg(windows)]
    native_load_attempted: bool,
    #[cfg(windows)]
    _experimental: Option<crate::rebirth_experimental_policy::Selection>,
    #[cfg(windows)]
    _leases: [std::os::windows::io::OwnedHandle; 2],
    #[cfg(windows)]
    _state_pins: Vec<std::fs::File>,
    #[cfg(all(windows,feature="rebirth-local-qa"))]
    _qa_pins: Vec<std::fs::File>,
}

impl Authorization {
    pub(crate) fn start_ultrawide(&self,original:&[u8])->Result<()> {
        #[cfg(windows)]
        if let Some(plan)=&self.ultrawide {plan.start(original)?;}
        #[cfg(not(windows))]
        let _=original;
        Ok(())
    }

    /// Called only in the authorized public Run dispatch; the retained
    /// selection pins its approved files for the remaining process lifetime.
    pub(crate) fn load_native_mods(&mut self) -> Result<()> {
        #[cfg(windows)]
        {
            ensure!(!self.native_load_attempted, "Native mod loading was already attempted");
            self.native_load_attempted = true;
            windows_policy::load_approved_native_mods(self.native_mods.as_ref(),
                windows_policy::select_xinput,windows_policy::load_native_library)
        }
        #[cfg(not(windows))]
        { anyhow::bail!("Public native mods are available on Windows only") }
    }
}

pub(crate) fn supported(command: &Command) -> bool {
    match command {
        Command::Run { execute: true, unimplemented: Unimplemented::Trap, strict: false, title_args, .. } => title_args.is_empty() || title_args.as_slice() == ["-skipToIIS"],
        Command::PrepareShaders { paths, jobs, .. } => paths.len() == 1 && jobs.is_none_or(|n| (1..=24).contains(&n)),
        _ => false,
    }
}

fn public_ultrawide_flag(command:&Command,value:Option<&std::ffi::OsStr>)->Result<bool> {
    let on=match value {
        None=>false,
        Some(v) if v=="0"=>false,
        Some(v) if v=="1"=>true,
        _=>anyhow::bail!("Invalid Ultrawide selection; expected 0 or 1"),
    };
    ensure!(!on || matches!(command,Command::Run{execute:true,..}),"Ultrawide is available only during Play");
    Ok(on)
}

fn release_id(id: &str) -> bool {
    id.split_once('-').is_some_and(|(commit,time)| commit.len()==12 &&
        commit.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        && time.len()==14 && time.bytes().all(|c| c.is_ascii_digit()))
}

fn trust_configured() -> bool {
    let key = include_str!("../../../launcher/src-tauri/src/updater/update-public-key.hex").trim_end_matches(['\r','\n']);
    key.len() == 64 && key.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        && key.bytes().any(|c| c != b'0')
}

pub(crate) fn prepare_title(command: &Command, cfg: &larp_core::Config) -> Result<Vec<u8>> {
    use larp_game::title_identity::{EXE_NAME, EXE_LIMIT};
    let game = cfg.game_dir.as_deref().context("Select a title folder in the Rebirth launcher")?;
    let target = game.join(EXE_NAME);
    local_path(game)?;
    larp_core::rebirth::check(&target)?;
    larp_core::ensure_outside_repo(game)?;
    let base = larp_core::rebirth::root()?;
    ensure!(!larp_core::rebirth::state_paths_overlap(&base,game),"The title folder overlaps Rebirth state");
    larp_core::rebirth::validate_state_pair(&base,&cfg.data_dir,&cfg.cache_dir,Some(game))?;
    let chosen = match command {
        Command::Run { exe, .. } => exe.as_path(),
        Command::PrepareShaders { paths, .. } if paths.len()==1 => paths[0].as_path(),
        _ => anyhow::bail!("Unsupported public launch command"),
    };
    let expected = if matches!(command, Command::Run { .. }) { target.as_path() } else { game };
    ensure!(chosen == expected, "Selected title path differs from this launch");
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1);
    }
    let mut file = options.open(&target).context("Opening the selected title")?;
    let meta = file.metadata()?;
    ensure!(meta.is_file() && (1..=EXE_LIMIT).contains(&meta.len()), "Invalid title executable size");
    use std::io::Read;
    let mut original = Vec::new();
    (&mut file).take(meta.len()+1).read_to_end(&mut original)?;
    ensure!(original.len() as u64 == meta.len(), "The selected title changed while reading");
    let hash = blake3::hash(&original).to_hex();
    let known = larp_game::identify(hash.as_str()).context("Unsupported title build; no title was executed")?;
    if let Some(manifest) = larp_game::manifest::find_title_manifest(game) {
        larp_core::rebirth::check(&manifest)?;
        let meta = std::fs::metadata(&manifest)?;
        ensure!(meta.is_file() && meta.len() <= 256 * 1024, "Invalid title manifest");
    }
    let found = crate::run::load_title(game, || Some(known));
    ensure!(found.id == known.title_id, "The selected title manifest does not match its executable");
    Ok(original)
}

fn local_path(path: &Path) -> Result<()> {
    larp_core::rebirth::check(path)?;
    ensure!(path.is_absolute(), "Expected a local absolute path");
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let mut parts=path.components();
        ensure!(matches!(parts.next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)))
            && matches!(parts.next(),Some(Component::RootDir)), "Expected a fixed local drive");
        ensure!(parts.all(|c| matches!(c,Component::Normal(n) if n.to_str().is_some_and(|s| !s.ends_with(['.',' ']) && !s.contains([':', '~']) && !s.chars().any(char::is_control)))), "Unsafe path component");
        use std::os::windows::ffi::OsStrExt;
        let root=path.ancestors().last().context("No drive root")?;
        let wide:Vec<u16>=root.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: drive root is nul-terminated.
        ensure!(unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(wide.as_ptr()) }==3, "Expected a fixed local drive");
    }
    Ok(())
}

#[cfg(windows)]
mod windows_policy {
    use super::*;
    use crate::rebirth_native_mod_policy as native_mod_policy;
    use crate::rebirth_experimental_policy as experimental_policy;
    use std::{ffi::{OsStr, OsString}, os::windows::{ffi::{OsStrExt, OsStringExt}, fs::OpenOptionsExt, io::{FromRawHandle, OwnedHandle}}, ptr::null_mut};
    use windows_sys::Win32::{
        Foundation::{HANDLE, INVALID_HANDLE_VALUE}, Security::TOKEN_QUERY,
        Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle, GetFinalPathNameByHandleW},
        System::{Threading::{GetCurrentProcess, GetCurrentProcessId, OpenProcessToken, OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION}, Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS}, LibraryLoader::{LoadLibraryExW, SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_APPLICATION_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32}},
        UI::Shell::GetUserProfileDirectoryW,
    };

    /// The launcher and core each read the local consent and pin the reviewed
    /// inventory independently. The inherited value is a digest, never a file
    /// path, an enable-only flag, or authority on its own.
    pub(super) struct AuthorizedNativeMods {
        base: PathBuf,
        approval_base: PathBuf,
        build_id: String,
        selection: native_mod_policy::Selection,
    }

    pub(super) fn authorize_native_mods(
        command: &Command,
        base: &Path,
        build: &str,
        no_mods: Option<&OsStr>,
        requested: Option<&OsStr>,
    ) -> Result<Option<AuthorizedNativeMods>> {
        authorize_native_mods_scoped(command,base,build,no_mods,requested,false)
    }

    pub(super) fn authorize_native_mods_scoped(
        command:&Command,base:&Path,build:&str,no_mods:Option<&OsStr>,
        requested:Option<&OsStr>,qa:bool,
    )->Result<Option<AuthorizedNativeMods>> {
        match (no_mods.and_then(OsStr::to_str), requested) {
            (Some("1"), None) => return Ok(None),
            (Some("0"), Some(_)) => (),
            _ => anyhow::bail!("Invalid public native mod launch request"),
        }
        ensure!(matches!(command, Command::Run { execute: true, .. }) && supported(command),
            "Native mods are only available during an authorized public Play session");
        let digest = requested.and_then(OsStr::to_str).context("Invalid native mod inventory digest")?;
        ensure!(native_mod_policy::lower_hex(digest, 64), "Invalid native mod inventory digest");
        // No mod files are read unless the matching explicit local consent
        // exists for this exact paired release and requested digest.
        let approval_base=if qa {base.join("local-qa")}else{base.to_owned()};
        let approval=native_mod_policy::read_approval(&approval_base)?
            .context("Native mod permission is missing or revoked")?;
        ensure!(approval.build_id == build && approval.inventory_digest == digest,
            "Native mod permission does not match this release and inventory");
        let selection = native_mod_policy::scan(base)?;
        ensure!(approval.matches(build, &selection) && selection.digest == digest,
            "Native mod inventory changed; review it again in the launcher");
        Ok(Some(AuthorizedNativeMods {base:base.to_owned(),approval_base,build_id:build.to_owned(),selection}))
    }

    /// Only the held paths from the authenticated inventory are visited.
    /// A revoked permission, changed inventory or failed load stops startup.
    /// The original VISE proxy owns its bootstrap; the ordinary ViceHook
    /// planner alone delegates adjacent approved ASIs without double loading.
    pub(super) fn load_approved_native_mods(
        mods:Option<&AuthorizedNativeMods>,
        mut select_input:impl FnMut(Option<&Path>)->Result<()>,
        load:impl FnMut(&Path)->Result<()>,
    )->Result<()> {
        let Some(mods)=mods else {return select_input(None)};
        let approval=native_mod_policy::read_approval(&mods.approval_base)?
            .context("Native mod permission was revoked before loading")?;
        ensure!(approval.matches(&mods.build_id,&mods.selection),
            "Native mod permission changed before loading");
        // The retained selection pins existing bytes; repeat the bounded
        // inventory scan now to catch additions before a plugin host starts.
        let fresh=native_mod_policy::scan(&mods.base)?;
        ensure!(fresh.digest==mods.selection.digest && approval.matches(&mods.build_id,&fresh),
            "Native mod inventory changed before loading; review it again in the launcher");
        fresh.recheck_vise_plugin_path()?;
        select_input(fresh.vise_proxy())?;
        crate::mods::load_approved_paths(fresh.paths().map(Path::to_path_buf).collect(),load)
    }

    pub(super) fn select_xinput(proxy:Option<&Path>)->Result<()> {
        if let Some(proxy)=proxy {
            larp_hle::modules::gameinput::select_vise_xinput(proxy)
                .context("Could not initialize the approved VISE XInput proxy")?;
        }else{
            larp_hle::modules::gameinput::select_system_xinput()
                .context("Could not select the system XInput lane")?;
        }
        Ok(())
    }

    pub(super) fn load_native_library(path: &Path) -> Result<()> {
        ensure!(path.is_absolute(), "Native mod loader requires an absolute path");
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: the canonical explicit file is held by the independently
        // consented selection. Native code itself is not sandboxed. Restrict
        // implicit dependency search to the paired application and System32;
        // never search the mod folder, current directory, PATH or user dirs.
        let module = unsafe { LoadLibraryExW(wide.as_ptr(), null_mut(),
            LOAD_LIBRARY_SEARCH_APPLICATION_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if module.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        // The library must stay resident until the game process exits.
        Ok(())
    }

    fn token_base() -> Result<PathBuf> {
        let mut raw = null_mut();
        // SAFETY: query current process token into an initialized handle slot.
        ensure!(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) } != 0, "Could not read current Windows profile");
        // SAFETY: successful OpenProcessToken transferred a handle.
        let token = unsafe { OwnedHandle::from_raw_handle(raw) };
        use std::os::windows::io::AsRawHandle;
        let mut chars=[0u16;32768];
        let mut len=chars.len() as u32;
        // SAFETY: initialized buffer and live token handle.
        ensure!(unsafe { GetUserProfileDirectoryW(token.as_raw_handle(), chars.as_mut_ptr(), &mut len) }!=0
            && len>=2 && (len as usize)<=chars.len() && chars[len as usize-1]==0, "Could not resolve the Windows profile");
        let profile=PathBuf::from(OsString::from_wide(&chars[..len as usize-1]));
        let base=profile.join("AppData/Local").join(larp_core::rebirth::ID);
        local_path(&base)?;
        Ok(base)
    }

    fn simple_path(path: &Path) -> String {
        let text=path.to_string_lossy();
        text.strip_prefix(r"\\?\").unwrap_or(&text).replace('/', "\\").to_ascii_lowercase()
    }

    #[test]
    fn paired_paths_match_windows_separator_spelling() {
        let profile = Path::new(r"C:\Users\Example");
        let install = profile.join("AppData/Local").join("app.otormund.vodkarebirth").join("install");
        let actual = Path::new(r"C:\Users\Example\AppData\Local\app.otormund.vodkarebirth\install");
        assert_eq!(simple_path(actual), simple_path(&install));
        assert_eq!(simple_path(&actual.join("vodka.exe")), simple_path(&install.join("vodka.exe")));
        assert_eq!(simple_path(&actual.join("VODKA-REBIRTH-LAUNCHER.EXE")), simple_path(&install.join("vodka-rebirth-launcher.exe")));
        assert_eq!(simple_path(Path::new(r"\\?\C:\Users\Example\AppData\Local\app.otormund.vodkarebirth\install")), simple_path(&install));
        assert_ne!(simple_path(&actual.join("vodka.exe")), simple_path(&install.join("other.exe")));
        assert_ne!(simple_path(actual), simple_path(&profile.join("AppData/Local/other/install")));
    }
    fn validate_handle(raw: usize, expected: &Path) -> Result<()> {
        ensure!(raw != 0 && raw != usize::MAX, "Invalid inherited launch lease");
        let handle=raw as HANDLE;
        let mut info=BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: Windows validates the passed handle and the fixed output buffer.
        ensure!(unsafe { GetFileInformationByHandle(handle, &mut info) }!=0
            && info.nNumberOfLinks==1 && info.dwFileAttributes & (0x400|0x10)==0, "Invalid launch lease file");
        let mut chars=[0u16;32768];
        // SAFETY: Windows validates the handle, and buffer is writable.
        let len=unsafe { GetFinalPathNameByHandleW(handle, chars.as_mut_ptr(), chars.len() as u32, 0) } as usize;
        ensure!(len>0 && len<chars.len(), "Could not resolve inherited launch lease");
        let actual=PathBuf::from(OsString::from_wide(&chars[..len]));
        let parent=expected.parent().context("Missing expected lease parent")?.canonicalize()?;
        let path=parent.join(expected.file_name().context("Missing lease name")?);
        ensure!(simple_path(&actual)==simple_path(&path), "Inherited lease belongs to another installation/session");
        // The launcher's deny-share open must still prevent a second read handle.
        let result=std::fs::OpenOptions::new().read(true).share_mode(7).open(expected);
        ensure!(result.is_err_and(|e| e.raw_os_error()==Some(32)), "The inherited lease is not held exclusively");
        Ok(())
    }

    fn validate_parent(launcher: &Path) -> Result<()> {
        // This is a cooperative launch boundary, not protection against a
        // process already able to inject into this user's launcher.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        ensure!(snapshot != INVALID_HANDLE_VALUE, "Cannot identify the parent launcher");
        let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
        use std::os::windows::io::AsRawHandle;
        let mut entry=PROCESSENTRY32W::default();
        entry.dwSize=std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let pid=unsafe { GetCurrentProcessId() };
        let mut present=unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
        while present != 0 && entry.th32ProcessID != pid {
            present=unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
        }
        ensure!(present != 0 && entry.th32ParentProcessID != 0, "Missing parent launcher process");
        let raw=unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ParentProcessID) };
        ensure!(!raw.is_null(), "Could not query the parent launcher");
        let process=unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut path=[0u16;32768];
        let mut len=path.len() as u32;
        ensure!(unsafe { QueryFullProcessImageNameW(process.as_raw_handle(), 0, path.as_mut_ptr(), &mut len) } != 0
            && len>0 && (len as usize)<path.len(), "Could not resolve the parent launcher executable");
        let actual=PathBuf::from(OsString::from_wide(&path[..len as usize]));
        ensure!(simple_path(&actual)==simple_path(launcher), "Public commands must be started by the paired Rebirth launcher");
        Ok(())
    }

    fn inherited_lease(name: &str) -> Result<usize> {
        std::env::var(name).context("Start the public engine through the Vodka Rebirth launcher")?
            .parse::<usize>().context("Invalid inherited launch lease")
    }

    pub(super) fn authorize_experimental(command: &Command, base: &Path, build: &str,
        requested: Option<&OsStr>) -> Result<Option<experimental_policy::Selection>> {
        authorize_experimental_scoped(command,base,build,requested,false)
    }

    fn authorize_experimental_scoped(command: &Command,base:&Path,build:&str,
        requested:Option<&OsStr>,qa:bool)->Result<Option<experimental_policy::Selection>> {
        let Some(requested)=requested else { return Ok(None); };
        ensure!(matches!(command,Command::Run { execute:true,.. }), "Experimental runtime consent is Play-only");
        let lane=requested.to_str().and_then(experimental_policy::Lane::parse)
            .context("Invalid experimental runtime selector")?;
        let approval=(if qa {experimental_policy::read_qa_approval(base)?}
            else {experimental_policy::read_approval(base)?})
            .context("Explicit experimental runtime consent is required")?;
        let selection=experimental_policy::scan(base,lane)?;
        ensure!(approval.matches(build,&selection), "Experimental runtime consent does not match this build and package");
        Ok(Some(selection))
    }

    /// Optional runtime evidence request, not an activation grant. Only the
    /// already authenticated paired Play with one signed lane and no native
    /// mods may receive a nonce. Prepare, raw CLI and private playtest do not.
    pub(super) fn authorize_proof_nonce<'a>(command: &Command, selected: bool, native_mods: bool,
        nonce: Option<&'a OsStr>) -> Result<Option<&'a str>> {
        let Some(nonce)=nonce else { return Ok(None); };
        ensure!(matches!(command,Command::Run { execute:true,.. }) && selected && !native_mods,
            "Experimental frame proof requires an authorized signed Play without native mods");
        let nonce=nonce.to_str().context("Invalid experimental frame proof nonce")?;
        ensure!(native_mod_policy::lower_hex(nonce,32), "Invalid experimental frame proof nonce");
        Ok(Some(nonce))
    }

    pub(super) fn authorize(command: &Command) -> Result<Authorization> {
        ensure!(supported(command), "This command is not enabled in the public release");
        #[cfg(feature="rebirth-local-qa")]
        let qa_build=if crate::local_qa::mode(){Some(crate::local_qa::consent_build_id()?)}else{None};
        #[cfg(not(feature="rebirth-local-qa"))]
        let qa_build:Option<&str>=None;
        if qa_build.is_none() {
            ensure!(trust_configured() && release_id(env!("VODKA_BUILD_ID")), "No authenticated Rebirth release is configured; use its paired launcher");
            ensure!(std::env::var_os("REBIRTH_LOCAL_QA_RECEIPT_BLAKE3").is_none(),
                "Local QA receipt authorization cannot be used with a public release");
        }
        let base=token_base()?;
        let cfg=larp_core::Config::load()?;
        ensure!(larp_core::rebirth::root()?==base, "Public launch requires the actual Windows user profile");
        let state_pins=larp_core::rebirth::pin_state_pair(&base,&cfg.data_dir,&cfg.cache_dir,cfg.game_dir.as_deref())?;
        let install=base.join("install");
        let own=std::env::current_exe()?;
        larp_core::rebirth::check(&own)?;
        ensure!(simple_path(&own)==simple_path(&install.join("vodka.exe"))
            && simple_path(&std::env::current_dir()?)==simple_path(&install), "Start the public core from its paired Rebirth installation");
        let installer=inherited_lease("REBIRTH_LAUNCH_INSTALL_HANDLE")?;
        let session=inherited_lease("REBIRTH_LAUNCH_SESSION_HANDLE")?;
        ensure!(installer!=session, "Duplicate inherited launch leases");
        validate_handle(installer, &install.join(".vodka-install.lock"))?;
        validate_handle(session, &base.join("instance/running.lock"))?;
        // SAFETY: both handles were inherited and checked, and are distinct.
        let leases=unsafe { [OwnedHandle::from_raw_handle(installer as _),OwnedHandle::from_raw_handle(session as _)] };
        // Inherited leases exclude a cooperating updater. Never adopt a
        // candidate while a pending transaction still owns the active slot.
        update_start_policy::refuse_active_update(&base)?;
        let launcher=install.join("vodka-rebirth-launcher.exe");
        validate_parent(&launcher)?;
        larp_core::rebirth::check(&launcher)?;
        #[cfg(feature="rebirth-local-qa")]
        let qa_pins=if qa_build.is_some(){crate::local_qa::verify_install(&base)?}else{Vec::new()};
        if qa_build.is_none() {
            let meta=std::fs::metadata(&launcher)?;
            ensure!(meta.is_file() && meta.len()<=128*1024*1024, "Invalid paired launcher");
            let bytes=std::fs::read(&launcher)?;
            ensure!(bytes.windows(crate::BUILD_ID.len()).any(|x|x==crate::BUILD_ID.as_bytes()), "The launcher/core build IDs differ");
        }
        // No external mod paths, proxy injection or alternate SDK paths.
        for (name, expected) in [
            ("LARP_SHADER_REPLACE", install.join("shader-replace")),
            ("LARP_DLSS_PATH", install.join("dlss")),
            ("LARP_FSR_PATH", install.join("fsr")),
            ("LARP_XESS_PATH", install.join("xess")),
            ("LARP_STREAMLINE_DIR", install.join("streamline")),
            ("LARP_SDL_PATH", install.clone()),
            ("LARP_MNK_BINDINGS", cfg.data_dir.join("bindings.ini")),
        ] {
            if let Some(path)=std::env::var_os(name) {
                ensure!(Path::new(&path)==expected, "External public runtime path: {name}");
                larp_core::rebirth::check(&expected)?;
            }
        }
        let community=super::community_policy::requested(&install,
            matches!(command,Command::Run{execute:true,..}),|name|std::env::var_os(name))?;
        let community_selected=community.is_some();
        let community_pins=if let Some(choice)=&community {super::community_policy::pin(&install,choice)?}else{Vec::new()};
        for name in ["LARP_MODS_DIR","LARP_MODS_DIR_ONLY",
            "LARP_LATEWARP_PATH","LARP_FRAME_WARP_WITH_FG","LARP_NR_DIRECT_LEGACY","LARP_MFG_STREAMLINE_MOST",
            "LARP_RR_PROBE_DIR","LARP_AFTERMATH_PATH","LARP_DXIL"] {
            ensure!(std::env::var_os(name).is_none(), "Unsupported external plugin/diagnostic path: {name}");
        }

        let requested_resolution=if let Some(res)=std::env::var_os("LARP_RESOLUTION") {
            let res=res.to_str().context("Invalid public output size")?;
            ensure!(larp_game::settings::SETTINGS.iter().any(|def|def.key=="resolution" && def.choices.iter().any(|c|c.text==res)),"Unsupported public output size");
            larp_game::settings::output_choice(res)
        }else{None};
        let ultrawide=public_ultrawide_flag(command,std::env::var_os("LARP_ULTRAWIDE").as_deref())?;
        let original=prepare_title(command,&cfg)?;
        let no_mods=std::env::var_os("LARP_NO_MODS");
        let requested=std::env::var_os("REBIRTH_MODS_INVENTORY");
        let native_mods=if let Some(build)=qa_build {
            authorize_native_mods_scoped(command,&base,build,no_mods.as_deref(),requested.as_deref(),true)?
        }else{
            authorize_native_mods(command,&base,env!("VODKA_BUILD_ID"),no_mods.as_deref(),requested.as_deref())?
        };
        let requested_experimental=std::env::var_os("REBIRTH_EXPERIMENTAL_RUNTIME");
        let experimental=if let Some(build)=qa_build {
            authorize_experimental_scoped(command,&base,build,requested_experimental.as_deref(),true)?
        }else{
            authorize_experimental(command,&base,env!("VODKA_BUILD_ID"),requested_experimental.as_deref())?
        };
        let requested_proof=std::env::var_os("REBIRTH_EXPERIMENTAL_PROOF_NONCE");
        let signed_proof=experimental.as_ref().is_some_and(|selection|selection.lane!=experimental_policy::Lane::OpenNr);
        let proof_nonce=authorize_proof_nonce(command,signed_proof,native_mods.is_some() || community_selected,requested_proof.as_deref())?;
        // Restrict DLL lookup before any signature provider runs. The
        // optional experimental model is never loaded by this operation.
        // SAFETY: limit DLL searches to the trusted installation/System32.
        ensure!(unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_APPLICATION_DIR|LOAD_LIBRARY_SEARCH_SYSTEM32) }!=0, "Could not restrict public core DLL lookup");
        // Preparation starts no mods, even when a proxy is present in the
        // install. Establish the explicit System32 lane before any driver
        // or input initialization. A Run selects its authorized lane later.
        if matches!(command,Command::PrepareShaders{..}) {select_xinput(None)?;}
        use larp_gpu::rebirth_experimental::{Request,SignedLane};
        use experimental_policy::Lane;
        let request=experimental.as_ref().map(|selection|{
            let (lane,eligible):(SignedLane,fn(u32,&str,Option<u32>)->bool)=match selection.lane {
                Lane::Latewarp=>(SignedLane::Latewarp,|v,n,d|experimental_policy::eligible_lane(Lane::Latewarp,v,n,d)),
                Lane::SignedNr=>(SignedLane::SignedNr,|v,n,d|experimental_policy::eligible_lane(Lane::SignedNr,v,n,d)),
                Lane::OpenNr=>(SignedLane::OpenNr,|v,n,d|experimental_policy::eligible_lane(Lane::OpenNr,v,n,d)),
            };
            Request{lane,path:selection.path(),file:selection.file(),eligible,proof_nonce}
        });
        // None is an explicit denial for public mode (including Prepare).
        // The private playtest branch never initializes this public policy.
        larp_gpu::rebirth_experimental::set_public_policy(request)?;
        if let Some(choice)=community {
            use larp_gpu::streamline::{CommunityRequest,authorize_public_community};
            let request=match choice{
                super::community_policy::Choice::Int8{mode,fg}=>CommunityRequest::Int8{
                    dir:install.join("dlss-int8"),mode,fg,pins:community_pins},
                super::community_policy::Choice::Mfg{multiplier}=>CommunityRequest::Mfg{
                    path:install.join("mfg/MFGUnlocker.dll"),multiplier,pins:community_pins},
            };
            authorize_public_community(request)?;
        }
        // Only after pair/leases/paths/title validation may any mutable state be opened.
        for dir in [&cfg.data_dir,&cfg.cache_dir] {
            larp_core::rebirth::check(dir)?;
            std::fs::create_dir_all(dir)?;
        }
        larp_hle::modules::files::enable_public_state_write_guard(&base,&cfg.data_dir,&cfg.cache_dir)?;
        let ultrawide=if let Command::Run{exe,..}=command {
            crate::mods::public_ultrawide(&install,exe,requested_resolution,ultrawide)?
        }else{None};
        Ok(Authorization { original: matches!(command, Command::Run { .. }).then_some(original), ultrawide,native_mods,
            native_load_attempted: false, _experimental:experimental, _leases: leases, _state_pins:state_pins,
            #[cfg(feature="rebirth-local-qa")]
            _qa_pins:qa_pins })
    }

    #[cfg(test)]
    #[test]
    fn lease_handle_must_point_to_exclusive_expected_file() {
        let root=std::env::temp_dir().join(format!("rebirth-lease-{}",std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let lock=root.join("running.lock");
        let other=root.join("unrelated.lock");
        let file=std::fs::OpenOptions::new().create_new(true).read(true).write(true).share_mode(0).open(&lock).unwrap();
        use std::os::windows::io::AsRawHandle;
        let raw=file.as_raw_handle() as usize;
        assert!(validate_handle(raw,&lock).is_ok());
        assert!(validate_handle(raw,&other).is_err());
        assert!(validate_handle(0,&lock).is_err());
        drop(file);
        let shared=std::fs::OpenOptions::new().read(true).write(true).share_mode(7).open(&lock).unwrap();
        assert!(validate_handle(shared.as_raw_handle() as usize,&lock).is_err());
        drop(shared);
        std::fs::remove_file(&lock).unwrap();
        std::fs::remove_dir(&root).unwrap();
    }
}

pub(crate) fn authorize(command: &Command) -> Result<Authorization> {
    #[cfg(windows)]
    { windows_policy::authorize(command) }
    #[cfg(not(windows))]
    { let _=command; anyhow::bail!("Public Play is available on Windows only") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    #[test]
    fn ultrawide_requires_exact_play_flag_not_prepare_or_inherited_values() {
        use std::ffi::OsStr;
        let play=crate::Cli::try_parse_from(["vodka","run","fixture.exe","--execute"]).unwrap().command;
        let prep=crate::Cli::try_parse_from(["vodka","prepare-shaders","fixture"]).unwrap().command;
        for command in [&play,&prep] {
            assert!(!public_ultrawide_flag(command,None).unwrap());
            assert!(!public_ultrawide_flag(command,Some(OsStr::new("0"))).unwrap());
            for bad in ["","true","01"," 1","1 "] {
                assert!(public_ultrawide_flag(command,Some(OsStr::new(bad))).is_err());
            }
        }
        assert!(public_ultrawide_flag(&play,Some(OsStr::new("1"))).unwrap());
        assert!(public_ultrawide_flag(&prep,Some(OsStr::new("1"))).is_err());
    }

    #[test]
    fn public_command_shape_is_narrow() {
        for args in [
            vec!["vodka","run","game.exe","--execute"],
            vec!["vodka","run","game.exe","--execute","--","-skipToIIS"],
            vec!["vodka","prepare-shaders","folder","--prepare-mode","balanced"],
        ] { assert!(supported(&crate::Cli::try_parse_from(args).unwrap().command)); }
        for args in [
            vec!["vodka","run","game.exe"],
            vec!["vodka","run","game.exe","--execute","--strict"],
            vec!["vodka","run","game.exe","--execute","--","extra"],
            vec!["vodka","prepare-shaders","folder","another"],
            vec!["vodka","nvprofile"],
            vec!["vodka","translate","folder"],
        ] { assert!(!supported(&crate::Cli::try_parse_from(args).unwrap().command)); }
        assert!(release_id("abcdef123456-20261225000000"));
        assert!(!release_id("dev"));
    }
}
#[cfg(all(windows,test))]
mod native_mod_tests {
    use super::*;
    use super::windows_policy::{authorize_experimental, authorize_native_mods,authorize_native_mods_scoped, authorize_proof_nonce, load_approved_native_mods};
    use crate::rebirth_native_mod_policy as native_mod_policy;
    use clap::Parser;
    use std::ffi::OsStr;
    use std::fs;

    const BUILD: &str = "abcdef123456-20261225000000";
    const OTHER_BUILD: &str = "abcdef123457-20261225000000";

    // A header-only synthetic x64 PE (not an executable mod). The only
    // callback in this test records paths; it never invokes the OS loader.
    fn fixture_pe(marker: u8) -> Vec<u8> {
        let mut bytes=vec![0u8;512];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[60..64].copy_from_slice(&64u32.to_le_bytes());
        bytes[64..68].copy_from_slice(b"PE\0\0");
        bytes[68..70].copy_from_slice(&0x8664u16.to_le_bytes());
        bytes[70..72].copy_from_slice(&1u16.to_le_bytes());
        bytes[84..86].copy_from_slice(&240u16.to_le_bytes());
        bytes[86..88].copy_from_slice(&0x2000u16.to_le_bytes());
        bytes[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
        bytes[511]=marker;
        bytes
    }

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(0);
            // Test binaries are under target; the system TEMP may be a
            // redirected sandbox path that the real policy refuses.
            let exe=std::env::current_exe().unwrap();
            let dir=exe.parent().unwrap().join(format!("rebirth-core-native-fixture-{}-{}",std::process::id(),NEXT.fetch_add(1,Ordering::Relaxed)));
            fs::create_dir(&dir).unwrap();
            fs::create_dir(dir.join("install")).unwrap();
            fs::create_dir(dir.join("install/mods")).unwrap();
            fs::write(dir.join("install/mods/Zulu.asi"),fixture_pe(1)).unwrap();
            fs::write(dir.join("install/mods/alpha.dll"),fixture_pe(2)).unwrap();
            Self(dir)
        }
        fn base(&self) -> &Path { &self.0 }
        fn approve(&self) -> String {
            let selected=native_mod_policy::scan(self.base()).unwrap();
            let approval=native_mod_policy::Approval::for_selection(BUILD,&selected).unwrap();
            native_mod_policy::write_approval(self.base(),Some(&approval)).unwrap();
            selected.digest.clone()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            // Only these explicit fixture filenames and empty directories.
            for name in ["install/mods/Zulu.asi","install/mods/alpha.dll","install/mods/extra.dll",
                "install/mods/ViceHook.dll","local-qa/native-mods-consent.txt",native_mod_policy::CONSENT_FILE,
                "install/ViceHook.dll","install/vise_core.dll","install/xinput1_4.dll",
                "install/.vise-install-manifest.json","install/plugins/vise-menu.asi"] {
                let _=fs::remove_file(self.0.join(name));
            }
            for name in ["install/mods","install/plugins","install/scripts","install","local-qa"] { let _=fs::remove_dir(self.0.join(name)); }
            let _=fs::remove_dir(&self.0);
        }
    }
    fn play() -> Command { crate::Cli::try_parse_from(["vodka","run","fixture.exe","--execute"]).unwrap().command }
    fn prep() -> Command { crate::Cli::try_parse_from(["vodka","prepare-shaders","fixture"]).unwrap().command }

    #[test]
    fn experimental_proof_nonce_requires_selected_play_without_native_mods() {
        let valid=OsStr::new("0123456789abcdef0123456789abcdef");
        assert_eq!(authorize_proof_nonce(&play(),true,false,Some(valid)).unwrap(),valid.to_str());
        for command in [play(),prep()] {
            assert_eq!(authorize_proof_nonce(&command,false,false,None).unwrap(),None);
        }
        assert!(authorize_proof_nonce(&prep(),true,false,Some(valid)).is_err());
        assert!(authorize_proof_nonce(&play(),false,false,Some(valid)).is_err());
        assert!(authorize_proof_nonce(&play(),true,true,Some(valid)).is_err());
        for malformed in ["", "0", "0123456789ABCDEF0123456789abcdef", "0123456789abcdef0123456789abcdeg",
            "0123456789abcdef0123456789abcdef "] {
            assert!(authorize_proof_nonce(&play(),true,false,Some(OsStr::new(malformed))).is_err());
        }
    }

    #[test]
    fn signed_experimental_selector_is_play_only_and_off_without_explicit_choice() {
        let absent=Path::new("unused nonexistent root");
        for command in [play(),prep()] {
            assert!(authorize_experimental(&command,absent,BUILD,None).unwrap().is_none());
        }
        for id in ["dlss-latewarp","dlss-nr","dlss-nr-compat"] {
            assert!(authorize_experimental(&prep(),absent,BUILD,Some(OsStr::new(id))).is_err());
        }
        for id in ["", "DLSS-NR-COMPAT", "dlss-int8", "mfg", "DLLSS-NR", "../dlss-nr"] {
            assert!(authorize_experimental(&play(),absent,BUILD,Some(OsStr::new(id))).is_err());
        }
        let fixture=Fixture::new();
        assert!(authorize_experimental(&play(),fixture.base(),BUILD,Some(OsStr::new("dlss-latewarp"))).is_err());
        assert!(authorize_experimental(&play(),fixture.base(),BUILD,Some(OsStr::new("dlss-nr"))).is_err());
        assert!(authorize_experimental(&play(),fixture.base(),BUILD,Some(OsStr::new("dlss-nr-compat"))).is_err());
    }

    #[test]
    fn default_off_never_reads_or_loads_mods_and_prepare_cannot_opt_in() {
        let absent=Path::new("unused nonexistent root");
        for command in [play(),prep()] {
            let selected=authorize_native_mods(&command,absent,BUILD,Some(OsStr::new("1")),None).unwrap();
            assert!(selected.is_none());
            load_approved_native_mods(selected.as_ref(), |proxy|{assert!(proxy.is_none());Ok(())},
                |_| panic!("no mod loader callback when disabled")).unwrap();
        }
        let digest="a".repeat(64);
        for (command, no_mods, requested) in [
            (prep(),Some("0"),Some(digest.as_str())),
            (play(),Some("1"),Some(digest.as_str())),
            (play(),Some("0"),None),
            (play(),None,None),
            (play(),Some("true"),None),
            (play(),Some("0"),Some("bad")),
        ] {
            assert!(authorize_native_mods(&command,absent,BUILD,no_mods.map(OsStr::new),requested.map(OsStr::new)).is_err());
        }
    }

    #[test]
    fn matching_held_inventory_loads_exact_paths_in_order_and_stops_on_failure() {
        let fixture=Fixture::new();
        let digest=fixture.approve();
        let selected=authorize_native_mods(&play(),fixture.base(),BUILD,Some(OsStr::new("0")),Some(OsStr::new(&digest))).unwrap().unwrap();
        assert!(fs::write(fixture.base().join("install/mods/alpha.dll"),fixture_pe(3)).is_err());
        let mut observed=Vec::new();
        load_approved_native_mods(Some(&selected), |proxy|{assert!(proxy.is_none());Ok(())},
            |path| { observed.push(path.to_owned()); Ok(()) }).unwrap();
        let mut expected=vec![fixture.base().join("install/mods/alpha.dll"),fixture.base().join("install/mods/Zulu.asi")];
        expected.sort(); // Original host planner filename order.
        assert_eq!(observed,expected);
        let mut calls=0;
        assert!(load_approved_native_mods(Some(&selected), |_|Ok(()),
            |_| { calls+=1; anyhow::bail!("fixture load failure") }).is_err());
        assert_eq!(calls,1);
        fs::write(fixture.base().join("install/mods/extra.dll"),fixture_pe(3)).unwrap();
        assert!(load_approved_native_mods(Some(&selected), |_|panic!("changed inventory must not select input"),
            |_|panic!("changed inventory must not load")).is_err());
        fs::remove_file(fixture.base().join("install/mods/extra.dll")).unwrap();
        native_mod_policy::write_approval(fixture.base(),None).unwrap();
        assert!(load_approved_native_mods(Some(&selected), |_|panic!("revoked consent must not select input"),
            |_|panic!("revoked consent must not load")).is_err());
    }

    #[test]
    fn approved_vise_proxy_selected_once_without_loading_bundle_members_again() {
        use std::cell::RefCell;
        let fixture=Fixture::new();
        let install=fixture.base().join("install");
        // Header-only synthetic PE fixtures, no executable instructions or
        // real signer/module. The same local manifest grammar as VISE imports.
        let mut proxy=fixture_pe(10);
        let marker=b"vise_core_bootstrap\0";
        proxy[320..320+marker.len()].copy_from_slice(marker);
        let flag:Vec<u8>="VISE_XINPUT_NO_BOOTSTRAP\0".encode_utf16().flat_map(u16::to_le_bytes).collect();
        proxy[360..360+flag.len()].copy_from_slice(&flag);
        let files=[("ViceHook.dll",fixture_pe(11)),("vise_core.dll",fixture_pe(12)),("xinput1_4.dll",proxy)];
        let mut hashes=serde_json::Map::new();
        for (name,bytes) in &files {
            fs::write(install.join(name),bytes).unwrap();
            let sha=crate::rebirth_experimental_policy::windows_files::sha256(bytes.as_slice()).unwrap();
            hashes.insert(name.to_string(),serde_json::Value::String(sha));
        }
        let manifest=serde_json::json!({"schema":"vise.installer_manifest.v1",
            "bundle_name":"VISE-Runner-Bundle-0.9.8-windows-x64",
            "installed_files":["ViceHook.dll","vise_core.dll","xinput1_4.dll"],"file_hashes":hashes});
        fs::write(install.join(".vise-install-manifest.json"),serde_json::to_vec(&manifest).unwrap()).unwrap();
        fs::create_dir(install.join("plugins")).unwrap();
        fs::create_dir(install.join("scripts")).unwrap();
        fs::write(install.join("plugins/vise-menu.asi"),fixture_pe(13)).unwrap();
        fs::create_dir(fixture.base().join("local-qa")).unwrap();
        let selection=native_mod_policy::scan(fixture.base()).unwrap();
        let consent=native_mod_policy::Approval::for_selection(BUILD,&selection).unwrap();
        native_mod_policy::write_approval(&fixture.base().join("local-qa"),Some(&consent)).unwrap();
        let selected=authorize_native_mods_scoped(&play(),fixture.base(),BUILD,Some(OsStr::new("0")),
            Some(OsStr::new(&selection.digest)),true).unwrap().unwrap();
        let calls=RefCell::new(Vec::new());
        load_approved_native_mods(Some(&selected),|proxy|{
            calls.borrow_mut().push(proxy.expect("approved VISE proxy").to_owned());Ok(())
        },|path|{calls.borrow_mut().push(path.to_owned());Ok(())}).unwrap();
        let mut ordinary=vec![install.join("mods/alpha.dll"),install.join("mods/Zulu.asi")];
        ordinary.sort();
        let mut expected=vec![install.join("xinput1_4.dll")];
        expected.extend(ordinary);
        assert_eq!(calls.into_inner(),expected,"VISE proxy once, only ordinary mods afterwards");
    }

    #[test]
    fn qa_consent_is_separate_and_ordinary_vicehook_owns_adjacent_asis() {
        let fixture=Fixture::new();
        fs::create_dir(fixture.base().join("local-qa")).unwrap();
        fs::write(fixture.base().join("install/mods/ViceHook.dll"),fixture_pe(4)).unwrap();
        let digest=fixture.approve();
        let no_mods=Some(OsStr::new("0"));let requested=Some(OsStr::new(&digest));
        assert!(authorize_native_mods_scoped(&play(),fixture.base(),BUILD,no_mods,requested,true).is_err());
        let inventory=native_mod_policy::scan(fixture.base()).unwrap();
        let consent=native_mod_policy::Approval::for_selection(BUILD,&inventory).unwrap();
        native_mod_policy::write_approval(&fixture.base().join("local-qa"),Some(&consent)).unwrap();
        assert!(authorize_native_mods_scoped(&prep(),fixture.base(),BUILD,no_mods,requested,true).is_err());
        let selected=authorize_native_mods_scoped(&play(),fixture.base(),BUILD,no_mods,requested,true).unwrap().unwrap();
        let mut observed=Vec::new();
        load_approved_native_mods(Some(&selected),|proxy|{assert!(proxy.is_none());Ok(())},
            |path|{observed.push(path.to_owned());Ok(())}).unwrap();
        let mut expected=vec![fixture.base().join("install/mods/alpha.dll"),fixture.base().join("install/mods/ViceHook.dll")];
        expected.sort();
        assert_eq!(observed,expected,"The host loads the adjacent approved ASI; core never loads it twice");
        let mut attempted=Vec::new();
        assert!(load_approved_native_mods(Some(&selected),|_|Ok(()),|path|{
            attempted.push(path.to_owned());
            if path.ends_with("ViceHook.dll"){anyhow::bail!("fixture host failure");}
            Ok(())
        }).is_err());
        assert!(!attempted.iter().any(|p|p.ends_with("Zulu.asi")));
        native_mod_policy::write_approval(&fixture.base().join("local-qa"),None).unwrap();
        assert!(load_approved_native_mods(Some(&selected),|_|panic!("QA revoke must stop input selection"),
            |_|panic!("QA revoke must stop native loads")).is_err());
        assert!(authorize_native_mods(&play(),fixture.base(),BUILD,no_mods,requested).is_ok(),
            "Revoking QA does not alter separate public consent");
    }

    #[test]
    fn stale_build_digest_or_changed_inventory_never_authorizes() {
        let fixture=Fixture::new();
        let digest=fixture.approve();
        let no_mods=Some(OsStr::new("0"));
        let requested=Some(OsStr::new(&digest));
        assert!(authorize_native_mods(&play(),fixture.base(),OTHER_BUILD,no_mods,requested).is_err());
        assert!(authorize_native_mods(&play(),fixture.base(),BUILD,no_mods,Some(OsStr::new(&"b".repeat(64)))).is_err());
        fs::write(fixture.base().join("install/mods/extra.dll"),fixture_pe(3)).unwrap();
        assert!(authorize_native_mods(&play(),fixture.base(),BUILD,no_mods,requested).is_err());
        fs::remove_file(fixture.base().join("install/mods/extra.dll")).unwrap();
        fs::write(fixture.base().join("install/mods/alpha.dll"),fixture_pe(7)).unwrap();
        assert!(authorize_native_mods(&play(),fixture.base(),BUILD,no_mods,requested).is_err());
        native_mod_policy::write_approval(fixture.base(),None).unwrap();
        assert!(authorize_native_mods(&play(),fixture.base(),BUILD,no_mods,requested).is_err());
    }
}