#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod benchmark;
mod bindings;
mod budget;
mod config;
mod cpu;
mod diagnostics;
mod displays;
mod first_run;
mod foundation;
mod hardware;
mod instance;
mod memory;
mod mods;
mod pcsetup;
mod platform;
mod playtime;
mod process;
#[path = "../../../crates/larp-core/src/rebirth.rs"]
mod rebirth;
#[path = "../../../crates/larp-core/src/rebirth_native_mod_policy.rs"]
mod rebirth_native_mod_policy;
#[path = "../../../crates/larp-core/src/rebirth_experimental_policy.rs"]
mod rebirth_experimental_policy;
mod experimental_activation;
mod qa_pair;
mod profiles;
mod quick_play;
mod runtimes;
mod save_import;
mod settings;
mod shortcut;
mod updater;
mod window_state;

#[cfg(test)]
mod tests_contract;

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, atomic::Ordering},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use config::{Config, LaunchOptions, validate_path};
use serde::Serialize;
use settings::Values;
use tauri::{AppHandle, Manager, State, WindowEvent, async_runtime};

#[derive(Clone)]
struct Launcher {
    base: PathBuf,
    operations: Arc<Mutex<()>>,
    runtime_batch: Arc<Mutex<(u64, Option<runtimes::InstallBatch>)>>,
    auto_runtime: Arc<(Mutex<usize>, Condvar)>,
    pc_checks: Arc<Mutex<()>>,
    settings_io: Arc<Mutex<bool>>,
    session: Arc<Mutex<quick_play::Session>>,
    runner: process::Runner,
    benchmark: Arc<benchmark::Control>,
}

impl Launcher {
    fn new(base: PathBuf) -> Self {
        Self {
            base,
            operations: Arc::default(),
            runtime_batch: Arc::default(),
            auto_runtime: Arc::default(),
            pc_checks: Arc::default(),
            settings_io: Arc::default(),
            session: Arc::default(),
            runner: process::Runner::default(),
            benchmark: Arc::default(),
        }
    }
}

struct AutoRuntimeGuard {
    state: Arc<(Mutex<usize>, Condvar)>,
}

impl AutoRuntimeGuard {
    fn enter(state: &Arc<(Mutex<usize>, Condvar)>) -> Self {
        let mut active = state.0.lock().unwrap_or_else(|e| e.into_inner());
        *active += 1;
        Self { state: Arc::clone(state) }
    }
}

impl Drop for AutoRuntimeGuard {
    fn drop(&mut self) {
        let mut active = self.state.0.lock().unwrap_or_else(|e| e.into_inner());
        *active = active.saturating_sub(1);
        if *active == 0 {
            self.state.1.notify_all();
        }
    }
}

fn cancel_and_wait_automatic_runtimes(state: &Launcher, timeout: Duration) -> Reply<()> {
    {
        let mut current = state.runtime_batch.lock().unwrap_or_else(|e| e.into_inner());
        if current.1.as_ref().is_some_and(|lease| lease.automatic)
            && let Some(active) = current.1.take()
        {
            active.cancel();
        }
    }
    let deadline = Instant::now() + timeout;
    let mut active = state.auto_runtime.0.lock().unwrap_or_else(|e| e.into_inner());
    while *active > 0 {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err("Runtimes are still finishing installation. Try Play again in a moment.".into());
        };
        let (guard, wait) = state.auto_runtime.1.wait_timeout(active, remaining).unwrap_or_else(|e| e.into_inner());
        active = guard;
        if wait.timed_out() && *active > 0 {
            return Err("Runtimes are still finishing installation. Try Play again in a moment.".into());
        }
    }
    Ok(())
}

type Reply<T> = std::result::Result<T, String>;

fn reply<T>(result: Result<T>) -> Reply<T> {
    result.map_err(|error| format!("{error:#}"))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Bootstrap {
    platform: platform::Capabilities,
    first_run: bool,
    app_version: String,
    system_language: Option<String>,
    config: Config,
    config_path: PathBuf,
    default_launch: LaunchOptions,
    single_key_actions: &'static [&'static str],
    definitions: Vec<settings::Definition>,
    notice: Option<String>,
    startup_status: Option<serde_json::Value>,
}

#[tauri::command]
async fn bootstrap(state: State<'_, Launcher>) -> Reply<Bootstrap> {
    let state = state.inner().clone();
    async_runtime::spawn_blocking(move || load_bootstrap(&state))
        .await
        .map_err(|error| error.to_string())?
}

fn load_bootstrap(state: &Launcher) -> Reply<Bootstrap> {
    load_when_available(state, || {})
}

fn load_when_available(state: &Launcher, waiting: impl FnOnce()) -> Reply<Bootstrap> {
    // A reload during an update must not persist migrations. If the update
    // fails, resume bootstrap after rollback instead of leaving an unwired UI.
    let _settings = match settings_write(&state.settings_io) {
        Ok(guard) => guard,
        Err(_) => {
            waiting();
            let _operation = state.operations.lock().unwrap();
            settings_write(&state.settings_io)?
        }
    };
    let config_path = state.base.join("launcher-config.json");
    let first_run = first_run::no_config(&config_path);
    let (config, notice) = match Config::load(&state.base) {
        Ok(config) => (config, None),
        Err(error) => (Config::read_state_selection(&state.base).ok().flatten().unwrap_or_else(||Config::initial(&state.base)), Some(format!("{error:#}"))),
    };
    Ok(Bootstrap {
        platform: platform::capabilities(&state.base, &config),
        first_run: first_run && notice.is_none(),
        app_version: qa_pair::app_version(),
        system_language: config::system_language(),
        config,
        config_path,
        default_launch: LaunchOptions::default(),
        single_key_actions: bindings::SINGLE_KEY_ACTIONS,
        definitions: settings::definitions(),
        notice,
        startup_status: state.session.lock().unwrap().take_status(),
    })
}

#[tauri::command]
async fn hardware_info() -> Reply<hardware::Hardware> {
    async_runtime::spawn_blocking(hardware::detect).await.map_err(|e|e.to_string())
}

#[tauri::command]
fn check_path(key: String, path: PathBuf) -> Reply<()> {
    reply(platform::check_path(&key, &path))
}

#[tauri::command]
fn select_state_root(state: State<'_, Launcher>,kind:String,path:PathBuf,expected_path:PathBuf,confirmed:bool)->Reply<config::Paths>{
    #[cfg(not(windows))]
    {let _=(state,kind,path,expected_path,confirmed);return Err("Alternate state directories require Windows".into());}
    #[cfg(windows)]
    {
        if !confirmed||!matches!(kind.as_str(),"data"|"cache"){return Err("Confirm the exact Rebirth state folder selection".into());}
        let (_operation,_settings)=begin_operation(&state,"Another launcher operation is in progress")?;
        if state.runner.busy(){return Err("Stop the current operation before changing state folders.".into());}
        reply((||{
            let base=rebirth::root()?;
            ensure!(base==state.base&&base==process::public_launch::actual_base()?,"Select state for this Windows user's Rebirth profile");
            let mut cfg=Config::read_state_selection(&base)?.unwrap_or_else(||Config::initial(&base));
            let (current,other)=if kind=="data"{(&cfg.paths.data_dir,&cfg.paths.cache_dir)}else{(&cfg.paths.cache_dir,&cfg.paths.data_dir)};
            ensure!(*current==expected_path,"State folder changed. Refresh the launcher before continuing.");
            let _install=if rebirth::runner(&base)?.is_some(){Some(instance::lock_install(&base.join("install"))?)}else{None};
            let nonce=crate::platform::proof_random_hex(16).context("Could not generate local state ownership ID")?;
            let selected=rebirth::register_state_root(&base,&kind,&path,other,Some(&cfg.paths.game_dir),&nonce)?;
            if kind=="data"{cfg.paths.data_dir=selected;cfg.paths.bindings=PathBuf::new();}
            else{cfg.paths.cache_dir=selected;}
            cfg.save_state_selection(&base,&kind)?;
            Ok(cfg.paths)
        })())
    }
}

#[tauri::command]
async fn launch_readiness(larp_exe: PathBuf) -> Reply<()> {
    async_runtime::spawn_blocking(move || reply(process::public_launch::verify_readiness(&larp_exe)))
        .await.map_err(|e| e.to_string())?
}

#[tauri::command]
fn is_bundled_shader_dir(larp_exe: PathBuf, path: PathBuf) -> bool {
    pcsetup::shaders::is_bundled_shader_dir(&larp_exe, &path)
}

/// Asked right before the setting changes, so a click never leads to a pack
/// that the next start refuses.
#[tauri::command]
async fn check_bundled_shaders(larp_exe: PathBuf) -> Reply<()> {
    async_runtime::spawn_blocking(move || reply(process::public_launch::verify_pair_readiness(&larp_exe)))
        .await
        .map_err(|error| error.to_string())?
}

// The mutex serializes saves. A transition to frozen waits for the last
// writer, then releases the mutex so a late IPC cannot block the UI thread
// (including CloseRequested) during a download.
fn settings_write(io: &Mutex<bool>) -> Reply<MutexGuard<'_, bool>> {
    let frozen = io.lock().unwrap();
    if *frozen {
        return Err("An update is in progress".into());
    }
    Ok(frozen)
}

// Adapted from pLexiiCoGrapher's skuza-oss/vodka#1394. Always take operations
// first. While it is held, no update can freeze the launcher, so operations
// that don't touch settings can release the second guard immediately.
fn begin_operation<'a>(
    state: &'a Launcher,
    busy: &str,
) -> Reply<(MutexGuard<'a, ()>, MutexGuard<'a, bool>)> {
    let operation = state.operations.try_lock().map_err(|_| busy.to_owned())?;
    let settings = settings_write(&state.settings_io)?;
    Ok((operation, settings))
}

fn freeze_for_update<T>(state: &Launcher, update: impl FnOnce() -> Result<T>) -> Result<T> {
    let (_operation, mut frozen) =
        begin_operation(state, "Another installation or update is already in progress")
            .map_err(anyhow::Error::msg)?;
    ensure!(!state.runner.busy(), "Stop Vodka Rebirth before installing an update");
    // A PC probe may be waiting on the NVIDIA driver. Never freeze editing
    // behind it. New probes must pass the settings gate after taking this lock.
    let checks = state.pc_checks.try_lock()
        .map_err(|_| anyhow::anyhow!("Checking your PCâ€¦"))?;
    *frozen = true;
    drop(checks);
    drop(frozen);
    let result = update();
    // On success the replacement process owns settings from now on.
    if result.is_err() {
        *state.settings_io.lock().unwrap() = false;
    }
    result
}

#[test]
fn updater_rejects_a_busy_pc_probe_without_freezing_settings() {
    let state = Launcher::new(PathBuf::new());
    guarded_pc_checks(&state, || {
        let update = freeze_for_update(&state, || -> Result<()> { panic!("overlapped probe") });
        assert_eq!(update.unwrap_err().to_string(), "Checking your PCâ€¦");
        assert!(settings_write(&state.settings_io).is_ok());
    }).unwrap();
    freeze_for_update(&state, || Ok(())).unwrap();
}

#[test]
fn updater_webview_reload_can_bootstrap_after_a_failed_install() {
    let temp = tempfile::tempdir().unwrap();
    let state = Launcher::new(temp.path().to_owned());
    let replacement = state.clone();
    let mut reloaded = None;
    let failure = freeze_for_update(&state, || -> Result<()> {
        let (notify, pending) = std::sync::mpsc::channel();
        reloaded = Some(std::thread::spawn(move || {
            load_when_available(&replacement, || notify.send(()).unwrap())
        }));
        pending.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        anyhow::bail!("failed to restart")
    });
    assert_eq!(failure.unwrap_err().to_string(), "failed to restart");
    let boot = reloaded.unwrap().join().unwrap().unwrap();
    assert_eq!(boot.config_path, state.base.join("launcher-config.json"));
}

#[test]
fn updater_drains_saves_rejects_late_writes_and_reopens_only_on_failure() {
    let state = Launcher::new(PathBuf::new());
    let writer = settings_write(&state.settings_io).unwrap();
    std::thread::scope(|scope| {
        let child = scope.spawn(|| {
            freeze_for_update(&state, || -> Result<()> {
                assert!(state.operations.try_lock().is_err());
                assert!(*state.settings_io.try_lock().unwrap());
                assert!(settings_write(&state.settings_io).is_err());
                anyhow::bail!("simulated update failure")
            })
        });
        assert!(!child.is_finished());
        drop(writer);
        assert_eq!(
            child.join().unwrap().unwrap_err().to_string(),
            "simulated update failure"
        );
    });
    assert!(settings_write(&state.settings_io).is_ok());
    assert!(change_mod(&state, || Ok(())).is_ok());
    guarded_pc_checks(&state, || {
        assert!(state.operations.try_lock().is_ok());
        assert!(state.settings_io.try_lock().is_ok());
    })
    .unwrap();
    freeze_for_update(&state, || Ok(())).unwrap();
    assert!(settings_write(&state.settings_io).is_err());
}

#[test]
fn updater_success_rejects_late_operations_and_cannot_be_thawed_by_a_retry() {
    let temp = tempfile::tempdir().unwrap();
    let state = Launcher::new(temp.path().to_owned());
    let path = state.base.join("launcher-config.json");
    let original = br#"{"language":"obsolete"}"#;
    fs::write(&path, original).unwrap();

    freeze_for_update(&state, || Ok(())).unwrap();
    let frozen = "An update is in progress";
    let retry = freeze_for_update(&state, || -> Result<()> { panic!("ran a second update") });
    assert_eq!(retry.unwrap_err().to_string(), frozen);
    assert_eq!(load_bootstrap(&state).err().as_deref(), Some(frozen));
    assert_eq!(fs::read(path).unwrap().as_slice(), original);
    let change = change_mod(&state, || -> Result<()> { panic!("changed mods") });
    assert_eq!(change.unwrap_err(), frozen);
    assert_eq!(guarded_pc_checks(&state, || ()).unwrap_err(), frozen);
    let install = runtime_operation(&state, &state.base.join("vodka.exe"), false, |_| panic!("installed"));
    assert_eq!(install.err().unwrap().to_string(), frozen);
    assert!(*state.settings_io.try_lock().unwrap());
    assert!(state.operations.try_lock().is_ok());
}

#[test]
fn automatic_runtime_install_only_reserves_the_installation() {
    crate::tests_contract::isolated_rebirth(|_, _| {}, |base| {
        let state = Launcher::new(base.to_owned());
        let install = base.join("install");
        fs::create_dir(&install).unwrap();
        let exe = install.join("vodka.exe");
        fs::write(&exe, b"fixture").unwrap();
        runtime_operation(&state, &exe, true, |root| {
            assert!(begin_operation(&state, "busy").is_ok());
            assert!(instance::lock_install(root).is_err());
            Ok(())
        }).unwrap();
        freeze_for_update(&state, || Ok(())).unwrap();
        assert!(runtime_operation(&state, &exe, true, |_| panic!("frozen")).is_err());
    });
}

#[test]
fn updater_runtime_install_keeps_operations_exclusive_and_settings_available() {
    crate::tests_contract::isolated_rebirth(|_, _| {}, |base| {
        let state = Launcher::new(base.to_owned());
        let install = base.join("install");
        fs::create_dir(&install).unwrap();
        let exe = install.join("vodka.exe");
        fs::write(&exe, b"fixture").unwrap();
        runtime_operation(&state, &exe, false, |_| {
            assert!(!*state.settings_io.try_lock().unwrap());
            assert!(state.operations.try_lock().is_err());
            let update = freeze_for_update(&state, || -> Result<()> { panic!("overlapped install") });
            assert_eq!(
                update.unwrap_err().to_string(),
                "Another installation or update is already in progress"
            );
            Ok(())
        })
        .unwrap();
        freeze_for_update(&state, || Ok(())).unwrap();
    });
}

#[tauri::command]
fn save_config(
    app: AppHandle,
    state: State<'_, Launcher>,
    memory: State<'_, window_state::Memory>,
    config: Config,
) -> Reply<()> {
    let _lock = settings_write(&state.settings_io)?;
    reply(platform::ready(&state.base).and_then(|_| config::require_active_paths(&state.base,&config.paths)).and_then(|_| config.save(&state.base)))?;
    memory.set_enabled(config.remember_window_state);
    window_state::sync_windows_chrome(&app, &config.theme);
    Ok(())
}

#[tauri::command]
fn edit_profile(
    state: State<'_, Launcher>,
    config: Config,
    action: profiles::Action,
) -> Reply<(Config, Values)> {
    let (_operation, _settings) = begin_operation(&state, "profile-busy")?;
    if state.runner.busy() {
        return Err("profile-busy".into());
    }
    reply(platform::ready(&state.base))?;
    reply(config::require_active_paths(&state.base,&config.paths))?;
    profiles::edit(&state.base, config, action).map_err(|error| error.to_string())
}

#[tauri::command]
fn export_profile(state: State<'_, Launcher>, config: Config, path: PathBuf) -> Reply<()> {
    let _settings = settings_write(&state.settings_io)?;
    reply(profiles::export_checked(&state.base, config, &path))
}

#[tauri::command]
fn load_settings(state: State<'_, Launcher>, data_dir: PathBuf) -> Reply<Values> {
    let _lock = state.settings_io.lock().unwrap();
    reply(config::active_data_dir(&state.base,&data_dir).and_then(|dir| settings::load(&dir)))
}

#[tauri::command]
fn load_vram_observed(data_dir: PathBuf) -> Option<settings::VramObserved> {
    if !data_dir.is_absolute() { return None; }
    settings::load_vram_observed(&data_dir)
}

#[tauri::command]
fn save_settings(state: State<'_, Launcher>, data_dir: PathBuf, changes: Values) -> Reply<Values> {
    let _lock = settings_write(&state.settings_io)?;
    reply(config::active_data_dir(&state.base,&data_dir).and_then(|dir| {
        if changes.iter().any(|(k, v)| v != settings::DEFAULT && matches!(k.as_str(), "menu_key" | "panel_key" | "first_person_key"))
            && let Some(config) = Config::read_saved(&state.base)?
        {
            let path = bindings::resolve_path(&config.paths.bindings, &config.paths.game_dir, &dir, &state.base);
            bindings::check_assigned_keys(&path, &changes)?;
        }
        settings::save(&dir, &changes)
    }))
}

#[tauri::command]
fn load_bindings(
    state: State<'_, Launcher>,
    bindings_path: PathBuf,
    game_dir: PathBuf,
    data_dir: PathBuf,
) -> Reply<bindings::BindingsPayload> {
    let _lock = state.settings_io.lock().unwrap();
    reply(config::active_data_dir(&state.base,&data_dir))?;
    let target = bindings::resolve_path(&bindings_path, &game_dir, &data_dir, &state.base);
    reply(bindings::load(&target))
}

#[tauri::command]
fn save_bindings(
    state: State<'_, Launcher>,
    bindings_path: PathBuf,
    game_dir: PathBuf,
    data_dir: PathBuf,
    expected: bindings::Source,
    bindings: bindings::Bindings,
) -> Reply<bindings::BindingsPayload> {
    let _lock = settings_write(&state.settings_io)?;
    reply(config::active_data_dir(&state.base,&data_dir))?;
    reply(bindings::write_resolved(
        &bindings_path, &game_dir, &data_dir, &state.base, Some(&expected),
        |path| {
            bindings::check_shortcuts(path, &data_dir, &bindings)?;
            bindings::edit(path, &expected, Some(bindings.clone()))
        },
    ))
}

#[tauri::command]
fn reset_bindings(
    state: State<'_, Launcher>,
    bindings_path: PathBuf,
    game_dir: PathBuf,
    data_dir: PathBuf,
    expected: bindings::Source,
) -> Reply<bindings::BindingsPayload> {
    let _lock = settings_write(&state.settings_io)?;
    reply(config::active_data_dir(&state.base,&data_dir))?;
    reply(bindings::write_resolved(
        &bindings_path, &game_dir, &data_dir, &state.base, Some(&expected),
        |path| bindings::edit(path, &expected, None),
    ))
}

#[tauri::command]
async fn start_process(
    app: AppHandle,
    state: State<'_, Launcher>,
    config: Config,
    kind: process::Kind,
    changes: Values,
) -> Reply<()> {
    let state = state.inner().clone();
    async_runtime::spawn_blocking(move || launch_process(app, &state, Some(config), kind, changes))
        .await.map_err(|e| e.to_string())?
}

fn launch_process(
    app: AppHandle,
    state: &Launcher,
    config: Option<Config>,
    kind: process::Kind,
    changes: Values,
) -> Reply<()> {
    let quick_play = config.is_none();
    guarded_start(state, config, |config| {
        reply(config::require_active_paths(&state.base,&config.paths))?;
        reply(config.rebirth_layout(&state.base))?;
        if config.paths.larp_exe.as_os_str().is_empty() {
            return Err("Rebirth core is missing from its isolated install directory. No download was attempted.".into());
        }
        if !matches!(kind, process::Kind::Play | process::Kind::Shaders) {
            return Err("Driver profile changes remain disabled in Vodka Rebirth.".into());
        }
        reply(state.runner.start(app, &state.base, config, kind, changes, quick_play))
    })
}

fn guarded_start(
    state: &Launcher,
    config: Option<Config>,
    start: impl FnOnce(Config) -> Reply<()>,
) -> Reply<()> {
    // Quick-play (--play) bypasses the webview's runtime-auto join flow, so
    // cancel any background automatic runtime batch and wait briefly for its
    // install-folder lock to release before acquiring operations/runner locks.
    cancel_and_wait_automatic_runtimes(state, Duration::from_secs(5))?;
    let (_operation, _settings) =
        begin_operation(state, "Another installation or update is already in progress")?;
    if state.runner.busy() {
        return Err("An operation is already running".into());
    }
    // Only the owner may load (and potentially migrate) saved settings. Hold
    // the same guards for that read and the entire Play preflight.
    let config = match config {
        Some(config) => config,
        None => reply(Config::load(&state.base))?,
    };
    start(config)
}

#[tauri::command]
fn stop_process(state: State<'_, Launcher>) -> Reply<()> {
    reply(state.runner.stop())
}

#[derive(Serialize)]
struct RuntimeStatus {
    packages: Vec<runtimes::Status>,
    mismatch: Option<pcsetup::CoreMismatch>,
}

#[tauri::command]
async fn runtime_status(larp_exe: PathBuf) -> Reply<RuntimeStatus> {
    async_runtime::spawn_blocking(move || {
        let root = platform::validate_runtime(&larp_exe).and_then(|_| process::runtime_dir(&larp_exe)).ok();
        RuntimeStatus {
            packages: runtimes::list(root.as_deref()),
            mismatch: None, // No discovery of a second installation.
        }
    })
    .await
    .map_err(|error| error.to_string())
}

fn runtime_operation(
    state: &Launcher,
    exe: &Path,
    automatic: bool,
    action: impl FnOnce(&Path) -> Result<()>,
) -> Result<Vec<runtimes::Status>> {
    // Background transfers only need the installation lock. Reserving all
    // launcher operations over network I/O would block profiles and saves.
    let _operation = if automatic {
        None
    } else {
        let (operation, _settings) = begin_operation(state, "An installation is already in progress")
            .map_err(anyhow::Error::msg)?;
        Some(operation)
    };
    if state.runner.busy() {
        return Err(instance::InstallBusy(
            "Stop the current Vodka Rebirth operation before installing runtimes".into(),
        ).into());
    }
    let root = process::runtime_dir(exe)?;
    let _installation = instance::lock_install(&root)?;
    if automatic {
        drop(settings_write(&state.settings_io).map_err(instance::InstallBusy)?);
    }
    action(&root)?;
    Ok(runtimes::list(Some(&root)))
}

#[tauri::command]
fn begin_runtime_batch(state: State<'_, Launcher>, automatic: bool) -> u64 {
    let mut current = state.runtime_batch.lock().unwrap();
    if let Some(previous) = current.1.replace(runtimes::InstallBatch::new(automatic)) {
        previous.cancel();
    }
    current.0 += 1;
    current.0
}

#[tauri::command]
fn cancel_runtime_batch(state: State<'_, Launcher>, batch: u64) {
    let mut current = state.runtime_batch.lock().unwrap();
    if current.0 == batch && let Some(active) = current.1.take() {
        active.cancel();
    }
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum RuntimeFailure {
    Busy,
    Cancelled,
    // Preserve localized string errors for explicit repairs and download failures.
    #[serde(untagged)]
    Message(String),
}

fn runtime_failure(error: anyhow::Error, automatic: bool) -> RuntimeFailure {
    if automatic && error.is::<instance::InstallBusy>() {
        RuntimeFailure::Busy
    } else if automatic && error.is::<runtimes::InstallCancelled>() {
        RuntimeFailure::Cancelled
    } else {
        RuntimeFailure::Message(format!("{error:#}"))
    }
}

#[test]
fn runtime_contention_is_retryable_only_for_automatic_installs() {
    let dir = tempfile::tempdir().unwrap();
    let _held = instance::lock_install(dir.path()).unwrap();
    let error = || instance::lock_install(dir.path()).unwrap_err();
    let auto = runtime_failure(error(), true);
    assert_eq!(serde_json::to_value(auto).unwrap(), serde_json::json!({"kind":"busy"}));
    let manual = runtime_failure(error(), false);
    assert_eq!(serde_json::to_value(manual).unwrap(), error().to_string());
    let permanent = runtime_failure(anyhow::anyhow!("Access denied"), true);
    assert!(matches!(permanent, RuntimeFailure::Message(_)));
}

fn claim_runtime_batch(
    state: &Launcher,
    automatic: bool,
    batch: Option<u64>,
) -> Result<(runtimes::InstallBatch, Option<AutoRuntimeGuard>), RuntimeFailure> {
    if !automatic && batch.is_none() {
        return Ok((runtimes::InstallBatch::new(false), None));
    }
    let current = state.runtime_batch.lock().unwrap();
    let lease = current.1.as_ref()
        .filter(|lease| Some(current.0) == batch && lease.automatic == automatic)
        .ok_or_else(|| runtime_failure(runtimes::InstallCancelled.into(), automatic))?;
    // Register before releasing runtime_batch so quick-play cannot cancel
    // this lease and observe zero active installs between the two steps.
    let guard = automatic.then(|| AutoRuntimeGuard::enter(&state.auto_runtime));
    Ok((lease.clone(), guard))
}

#[test]
fn cancel_and_wait_automatic_runtimes_cancels_auto_batch_and_waits_for_release() {
    let state = Launcher::new(PathBuf::from("."));
    let auto_batch = runtimes::InstallBatch::new(true);
    let auto_clone = auto_batch.clone();
    state.runtime_batch.lock().unwrap().1 = Some(auto_batch);

    let (lease, guard) = claim_runtime_batch(&state, true, Some(0)).unwrap();
    assert_eq!(*state.auto_runtime.0.lock().unwrap(), 1);
    let waiter = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(25));
        drop(guard);
    });
    assert!(cancel_and_wait_automatic_runtimes(&state, Duration::from_secs(2)).is_ok());
    waiter.join().unwrap();
    assert!(auto_clone.remaining().is_err(), "automatic batch should be canceled");
    let cancelled = runtime_failure(lease.remaining().unwrap_err(), true);
    assert_eq!(serde_json::to_value(cancelled).unwrap(), serde_json::json!({"kind":"cancelled"}));
    assert!(matches!(claim_runtime_batch(&state, true, Some(0)), Err(RuntimeFailure::Cancelled)));
    assert!(matches!(claim_runtime_batch(&state, false, Some(0)), Err(RuntimeFailure::Message(_))));

    // Manual batches are not canceled by automatic quick-play cleanup.
    let manual_batch = runtimes::InstallBatch::new(false);
    let manual_clone = manual_batch.clone();
    state.runtime_batch.lock().unwrap().1 = Some(manual_batch);
    assert!(cancel_and_wait_automatic_runtimes(&state, Duration::from_millis(50)).is_ok());
    assert!(manual_clone.remaining().is_ok(), "manual batch must stay active");

    // Timeout returns a specific runtime message when an auto transfer is stuck.
    let _stuck = AutoRuntimeGuard::enter(&state.auto_runtime);
    let err = cancel_and_wait_automatic_runtimes(&state, Duration::from_millis(25)).unwrap_err();
    assert!(err.contains("Runtimes are still finishing installation"), "{err}");
}

/// Explicit NVIDIA SR-only download. The general runtime catalog and updater
/// remain unreachable from IPC. Never execute a runner to identify its runtime.
#[tauri::command]
async fn install_dlss_sr(
    app: AppHandle,
    state: State<'_, Launcher>,
    larp_exe: PathBuf,
    license_accepted: bool,
) -> Reply<Vec<runtimes::Status>> {
    #[cfg(windows)]
    {
        let state = state.inner().clone();
        async_runtime::spawn_blocking(move || {
            reply((|| {
                ensure!(license_accepted, "Accept the NVIDIA DLSS SDK license before downloading");
                let base = rebirth::root()?;
                ensure!(
                    state.base == base && rebirth::runner(&base)?.as_deref() == Some(&larp_exe),
                    "Only the local Rebirth install is allowed"
                );
                let pinned = runtimes::rebirth_dlss::PinnedInstall::open(&base.join("install"))?;
                runtime_operation(&state, &larp_exe, false, |root| {
                    ensure!(root == pinned.root(), "Only the local Rebirth install is allowed");
                    runtimes::rebirth_dlss::install(&app, &pinned)
                })
            })())
        })
        .await
        .map_err(|error| error.to_string())?
    }
    #[cfg(not(windows))]
    {
        let _ = (app, state, larp_exe, license_accepted);
        Err("DLSS download is available on Windows only".into())
    }
}

#[tauri::command]
async fn install_official_runtime(
    app: AppHandle,
    state: State<'_, Launcher>,
    larp_exe: PathBuf,
    runtime_id: String,
    license_accepted: bool,
) -> Reply<Vec<runtimes::Status>> {
    #[cfg(windows)]
    {
        let state = state.inner().clone();
        async_runtime::spawn_blocking(move || {
            reply((|| {
                ensure!(license_accepted && runtimes::rebirth_official::allowed_id(&runtime_id),
                    "Select an approved official runtime and accept its license before downloading");
                let base = rebirth::root()?;
                ensure!(
                    state.base == base && rebirth::runner(&base)?.as_deref() == Some(&larp_exe),
                    "Only the local Rebirth install is allowed"
                );
                let pinned = runtimes::rebirth_dlss::PinnedInstall::open(&base.join("install"))?;
                runtime_operation(&state, &larp_exe, false, |root| {
                    ensure!(root == pinned.root(), "Only the local Rebirth install is allowed");
                    runtimes::rebirth_official::install(&app, &pinned, &runtime_id)
                })
            })())
        })
        .await
        .map_err(|error| error.to_string())?
    }
    #[cfg(not(windows))]
    {
        let _ = (app, state, larp_exe, runtime_id, license_accepted);
        Err("Official runtime downloads are available on Windows only".into())
    }
}

#[tauri::command]
async fn experimental_runtime_status(state: State<'_, Launcher>) -> Reply<Vec<runtimes::ExperimentalStatus>> {
    #[cfg(windows)]
    {
        let base = state.base.clone();
        async_runtime::spawn_blocking(move || reply((|| {
            ensure!(base == rebirth::root()?, "Only Rebirth's experimental storage is allowed");
            runtimes::rebirth_experimental::list(&base)
        })())).await.map_err(|e| e.to_string())?
    }
    #[cfg(not(windows))]
    { let _ = state; Err("Experimental imports are available on Windows only".into()) }
}

#[tauri::command]
async fn experimental_activation_status(app: AppHandle) -> Reply<experimental_activation::ActivationStatus> {
    async_runtime::spawn_blocking(move || {
        let state=app.state::<Launcher>();
        let hardware=hardware::detect();
        if !rebirth_native_mod_policy::build_id_valid(qa_pair::activation_id()) {
            return Ok(experimental_activation::unavailable(&hardware,false));
        }
        change_local_install(&state,"Stop the current operation before changing experimental runtime permission.",
            || experimental_activation::status(&state.base,&hardware))
    }).await.map_err(|error|error.to_string())?
}

#[tauri::command]
async fn preview_experimental_activation(app: AppHandle, runtime_id: String) -> Reply<experimental_activation::Preview> {
    async_runtime::spawn_blocking(move || {
        let state=app.state::<Launcher>();
        change_local_install(&state,"Stop the current operation before changing experimental runtime permission.",
            || experimental_activation::preview(&state.base,&runtime_id,&hardware::detect()))
    }).await.map_err(|error|error.to_string())?
}

#[tauri::command]
async fn confirm_experimental_activation(app: AppHandle, runtime_id: String, build_id: String, sha256: String,
    license_accepted: bool, risk_accepted: bool) -> Reply<experimental_activation::ActivationStatus> {
    async_runtime::spawn_blocking(move || {
        let state=app.state::<Launcher>();
        change_local_install(&state,"Stop the current operation before changing experimental runtime permission.",
            || experimental_activation::confirm(&state.base,&runtime_id,&build_id,&sha256,license_accepted,risk_accepted,&hardware::detect()))
    }).await.map_err(|error|error.to_string())?
}

#[tauri::command]
async fn revoke_experimental_activation(app: AppHandle) -> Reply<experimental_activation::ActivationStatus> {
    async_runtime::spawn_blocking(move || {
        let state=app.state::<Launcher>();
        change_local_install(&state,"Stop the current operation before changing experimental runtime permission.",|| {
            experimental_activation::revoke(&state.base)?;
            experimental_activation::status(&state.base,&hardware::detect())
        })
    }).await.map_err(|error|error.to_string())?
}

#[tauri::command]
async fn download_experimental_runtime(
    app: AppHandle,
    state: State<'_, Launcher>,
    runtime_id: String,
    license_accepted: bool,
    risk_accepted: bool,
) -> Reply<Vec<runtimes::ExperimentalStatus>> {
    #[cfg(windows)]
    {
        let state = state.inner().clone();
        async_runtime::spawn_blocking(move || reply((|| {
            ensure!(license_accepted && risk_accepted && runtimes::experimental_id(&runtime_id),
                "Explicit license and experimental risk acceptance are required");
            let (_operation, _settings) = begin_operation(&state, "Another launcher operation is in progress")
                .map_err(anyhow::Error::msg)?;
            ensure!(!state.runner.busy(), "Stop the current operation before downloading");
            ensure!(state.base == rebirth::root()?, "Only Rebirth's experimental storage is allowed");
            runtimes::rebirth_experimental::download(&app, &state.base, &runtime_id)
        })())).await.map_err(|e| e.to_string())?
    }
    #[cfg(not(windows))]
    { let _ = (app, state, runtime_id, license_accepted, risk_accepted); Err("Experimental downloads are available on Windows only".into()) }
}

#[tauri::command]
async fn install_experimental_runtime(
    app: AppHandle,
    state: State<'_, Launcher>,
    runtime_id: String,
    license_accepted: bool,
    risk_accepted: bool,
) -> Reply<Vec<runtimes::Status>> {
    #[cfg(windows)]
    {
        let state = state.inner().clone();
        async_runtime::spawn_blocking(move || {
            if !license_accepted || !risk_accepted || !runtimes::experimental_id(&runtime_id) {
                return Err("Explicit license and experimental risk acceptance are required".into());
            }
            change_local_install(&state, "Stop the current operation before installing an experimental component",
                || runtimes::rebirth_experimental::install(&app, &state.base, &runtime_id))
        }).await.map_err(|e| e.to_string())?
    }
    #[cfg(not(windows))]
    { let _ = (app, state, runtime_id, license_accepted, risk_accepted); Err("Experimental installs are available on Windows only".into()) }
}

#[tauri::command]
async fn import_experimental_runtime(
    state: State<'_, Launcher>,
    runtime_id: String,
    source_dir: PathBuf,
    license_accepted: bool,
    risk_accepted: bool,
) -> Reply<Vec<runtimes::ExperimentalStatus>> {
    #[cfg(windows)]
    {
        let state = state.inner().clone();
        async_runtime::spawn_blocking(move || reply((|| {
            ensure!(license_accepted && risk_accepted && runtimes::experimental_id(&runtime_id),
                "Explicit license and experimental risk acceptance are required");
            let (_operation, _settings) = begin_operation(&state, "Another launcher operation is in progress")
                .map_err(anyhow::Error::msg)?;
            ensure!(!state.runner.busy(), "Stop the current operation before importing");
            ensure!(state.base == rebirth::root()?, "Only Rebirth's experimental storage is allowed");
            runtimes::rebirth_experimental::import(&state.base, &runtime_id, &source_dir)
        })())).await.map_err(|e| e.to_string())?
    }
    #[cfg(not(windows))]
    { let _ = (state, runtime_id, source_dir, license_accepted, risk_accepted); Err("Experimental imports are available on Windows only".into()) }
}

#[tauri::command]
async fn install_runtimes(
    app: AppHandle,
    state: State<'_, Launcher>,
    larp_exe: PathBuf,
    id: Option<String>,
    automatic: Option<bool>,
    batch: Option<u64>,
) -> Result<Vec<runtimes::Status>, RuntimeFailure> {
    let state = state.inner().clone();
    async_runtime::spawn_blocking(move || {
        let automatic = automatic.unwrap_or(false);
        // Keep the guard until runtime_operation has released the installation lock.
        let (lease, _auto_guard) = claim_runtime_batch(&state, automatic, batch)?;
        runtime_operation(&state, &larp_exe, automatic, |root| {
            platform::validate_runtime(&larp_exe)?;
            runtimes::install(&app, root, id.as_deref(), &lease)
        }).map_err(|error| runtime_failure(error, automatic))
    })
    .await
    .map_err(|error| RuntimeFailure::Message(error.to_string()))?
}

#[tauri::command]
async fn import_runtime(
    app: AppHandle,
    state: State<'_, Launcher>,
    larp_exe: PathBuf,
    id: String,
    files: Vec<PathBuf>,
) -> Reply<Vec<runtimes::Status>> {
    let state = state.inner().clone();
    async_runtime::spawn_blocking(move || {
        reply(runtime_operation(&state, &larp_exe, false, |root| {
            platform::validate_runtime(&larp_exe)?;
            runtimes::import(&app, root, &id, &files)
        }))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn check_update() -> Reply<updater::UpdateInfo> {
    platform::authorize_update_check()?;
    async_runtime::spawn_blocking(|| reply(updater::check()))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn previous_releases() -> Reply<Vec<updater::UpdateInfo>> {
    platform::authorize_update_check()?;
    async_runtime::spawn_blocking(|| reply(updater::previous_releases()))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn install_update(
    app: AppHandle,
    state: State<'_, Launcher>,
    tag: String,
    manifest_sha256: String,
) -> Reply<()> {
    let state = state.inner().clone();
    let result = async_runtime::spawn_blocking(move || {
        reply(freeze_for_update(&state, || {
            let exe = rebirth::runner(&state.base)?.context("Install the signed Rebirth pair first")?;
            updater::begin_authenticated_forward(&state.base, &exe, &tag, &manifest_sha256)
        }))
    })
    .await
    .map_err(|error| error.to_string())?;
    if result.is_ok() {
        app.exit(0);
    }
    result
}

/// Community links the launcher may open. Only these fixed URLs are accepted.
const COMMUNITY_LINKS: &[(&str, &str)] = &[
    ("nr-release", "https://github.com/NVIDIAGameWorks/rtx-remix/releases/tag/remix-1.6.1"),
    ("nr-license", "https://github.com/NVIDIAGameWorks/dxvk-remix/blob/0a6cd5b1ee814ec390c358e0c9c32ece8895ddc0/ThirdPartyLicenses.txt"),
    ("open-nr-license", "https://github.com/ShyVortex/dlss-unlocked/blob/NR-v0.10.11/Licenses/DISCLAIMER.txt"),
    ("int8-notices", "https://github.com/sdli1995/dlssg_for_sm86/blob/0.4.3-bugfix2/THIRD_PARTY_NOTICES.txt"),
    ("mfg-notice", "https://github.com/dashdogy/MFG-Unlocker/blob/v1.7.3/NOTICE.md"),
    ("frame-warp-info", "https://www.nvidia.com/en-us/geforce/news/reflex-2-frame-warp-available-now-in-the-finals/"),
    ("agility-license", "https://www.nuget.org/packages/Microsoft.Direct3D.D3D12/1.620.2/License"),
    ("sdl-license", "https://github.com/libsdl-org/SDL/blob/release-3.4.20/LICENSE.txt"),
    ("fsr-license", "https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/blob/7539ae8b6568ad29ed78a753404351daf3b5cca7/Kits/FidelityFX/docs/license.md"),
    ("xess-license", "https://github.com/intel/xess/blob/v3.0.2/LICENSE.txt"),
    ("streamline-license", "https://github.com/NVIDIA-RTX/Streamline/blob/v2.14.16/license.txt"),
    ("streamline-release", "https://github.com/NVIDIA-RTX/Streamline/releases/tag/v2.14.16"),
    ("streamline-notices", "https://github.com/NVIDIA-RTX/Streamline/blob/v2.14.16/3rd-party-licenses.md"),
    ("sdk-license", "https://learn.microsoft.com/legal/windows-sdk/license"),
    ("dlss-license", "https://github.com/NVIDIA/DLSS/blob/9981c6350dc58c0ce21f024fd65e31e851c31689/LICENSE.txt"),
    ("report-issue", diagnostics::ISSUE_URL),
    ("website", "https://github.com/otormund/Vodka-Rebirth"),
    ("releases", "https://github.com/otormund/Vodka-Rebirth/releases"),
    ("fluxer", "https://fluxer.gg/jyIFsqFi"),
    ("larpcity-releases", "https://github.com/larpcity/larp/releases"),
    ("nvidia-driver", "https://www.nvidia.com/en-us/geforce/drivers/"),
    ("virage", "https://github.com/VIrage-bench/VIrage"),
];

/// The folder `vodka.exe` runs from (its runtimes, the MFG ini), or the
/// launcher's own folder when vodka.exe is not chosen yet.
fn runtime_root(state: &Launcher, config: &Config) -> PathBuf {
    process::runtime_dir(&config.paths.larp_exe).unwrap_or_else(|_| state.base.clone())
}

// Serialize read-only Health snapshots without reserving Play's operation lock.
fn guarded_pc_checks<T>(state: &Launcher, check: impl FnOnce() -> T) -> Reply<T> {
    let _checks = state.pc_checks.lock().unwrap();
    drop(settings_write(&state.settings_io)?);
    Ok(check())
}

#[tauri::command]
async fn pc_checks(state: State<'_, Launcher>, config: Config, console: String, texture: String) -> Reply<Vec<pcsetup::Check>> {
    let state = state.inner().clone();
    async_runtime::spawn_blocking(move || {
        guarded_pc_checks(&state, || {
            pcsetup::health_checks(&config, &state.base, &console, &texture)
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

/// A manual read-only preview of the original NVIDIA heap profile change.
#[tauri::command]
async fn nv_profile_preview(state: State<'_, Launcher>) -> Reply<serde_json::Value> {
    #[cfg(windows)]
    {
        let state=state.inner().clone();
        async_runtime::spawn_blocking(move|| change_local_install(&state,
            "Stop the current operation before reviewing the NVIDIA profile.",
            || Ok(serde_json::to_value(platform::nvprofile::preview(&state.base)?)?)))
            .await.map_err(|e|e.to_string())?
    }
    #[cfg(not(windows))]
    { let _=state; Err("NVIDIA driver profiles are available on Windows only".into()) }
}

/// Explicit confirmation of the one issued preview; no automatic elevation.
#[tauri::command]
async fn nv_profile_apply(state: State<'_, Launcher>, token:String, accepted_risk:bool) -> Reply<serde_json::Value> {
    #[cfg(windows)]
    {
        let state=state.inner().clone();
        async_runtime::spawn_blocking(move|| change_local_install(&state,
            "Stop the current operation before applying the NVIDIA profile.",
            || Ok(serde_json::to_value(platform::nvprofile::apply(&state.base,&token,accepted_risk)?)?)))
            .await.map_err(|e|e.to_string())?
    }
    #[cfg(not(windows))]
    { let _=(state,token,accepted_risk); Err("NVIDIA driver profiles are available on Windows only".into()) }
}

#[tauri::command]
async fn pc_fix(state: State<'_, Launcher>, config: Config, id: String) -> Reply<String> {
    let state = state.inner().clone();
    async_runtime::spawn_blocking(move || {
        let (_operation, settings) =
            begin_operation(&state, "Another launcher operation is in progress")?;
        drop(settings);
        let root = runtime_root(&state, &config);
        reply(pcsetup::apply(&id, &config, &root))
    })
    .await
    .map_err(|error| error.to_string())?
}

/// The exact change a reviewed PC Setup fix would make (`pagefile`, `dxr`),
/// or its restore. Read-only.
#[tauri::command]
async fn pc_setup_preview(state: State<'_, Launcher>, config: Config, id: String, restore: bool) -> Reply<serde_json::Value> {
    let state = state.inner().clone();
    async_runtime::spawn_blocking(move || {
        let (_operation, settings) =
            begin_operation(&state, "Another launcher operation is in progress")?;
        drop(settings);
        reply(platform::setup_preview(&id, restore, &config))
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Applies a previewed change by its token (one UAC prompt). Only tokens the
/// preview issued are accepted, once.
#[tauri::command]
async fn pc_setup_apply(
    state: State<'_, Launcher>,
    config: Config,
    id: String,
    restore: bool,
    token: String,
) -> Reply<pcsetup::pagefile::Outcome> {
    let state = state.inner().clone();
    async_runtime::spawn_blocking(move || {
        let (_operation, settings) =
            begin_operation(&state, "Another launcher operation is in progress")?;
        drop(settings);
        if state.runner.busy() {
            return Err("Stop the game or shader preparation before changing PC settings.".into());
        }
        let root = runtime_root(&state, &config);
        let _installation = reply(instance::lock_setup(&id, &root, &config))?;
        reply(platform::setup_apply(&id, restore, &token, &config))
    })
    .await
    .map_err(|error| error.to_string())?
}

// The selected folder is the only external save source examined.
#[tauri::command]
async fn find_saves(data_dir: PathBuf, extra: PathBuf) -> Reply<Vec<pcsetup::SaveSource>> {
    async_runtime::spawn_blocking(move || reply((|| {
        save_import::copy_only::find_selected_saves(&rebirth::root()?, &data_dir, &extra)
    })())).await.map_err(|error| error.to_string())?
}

#[tauri::command]
fn open_link(name: String) -> Reply<()> {
    reply((|| {
        let url = COMMUNITY_LINKS
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, url)| *url)
            .context("Unknown link")?;
        platform::open(url.as_ref())
    })())
}

#[tauri::command]
fn list_mods(state: State<'_, Launcher>) -> mods::ModList {
    #[cfg(windows)]
    let _pinned = match runtimes::rebirth_dlss::PinnedInstall::open(&state.base.join("install")) {
        Ok(pinned) => pinned,
        Err(error) => return mods::local::unavailable(error),
    };
    mods::local::list(&state.base)
}

// Serialize changes with Play, shader preparation, save imports and updates.
fn change_mod<T>(state: &Launcher, change: impl FnOnce() -> Result<T>) -> Reply<T> {
    let (_operation, _settings) =
        begin_operation(state, "Another launcher operation is in progress")?;
    if state.runner.busy() {
        return Err("Stop the current operation before changing mods.".into());
    }
    reply(change())
}

fn change_local_mod<T>(state: &Launcher, change: impl FnOnce() -> Result<T>) -> Reply<T> {
    change_local_install(state,"Stop the current operation before changing mods.",change)
}

fn change_local_install<T>(state: &Launcher, busy: &str, change: impl FnOnce() -> Result<T>) -> Reply<T> {
    let (_operation,_settings)=begin_operation(state,"Another launcher operation is in progress")?;
    if state.runner.busy() { return Err(busy.to_owned()); }
    reply((|| {
        let base = rebirth::root()?;
        ensure!(state.base == base && rebirth::runner(&base)?.is_some(), "Only the local Rebirth install is allowed");
        #[cfg(windows)]
        ensure!(base == process::public_launch::actual_base()?, "Local runtime permission must use the current Windows profile");
        let root = base.join("install");
        #[cfg(windows)]
        let _pinned = runtimes::rebirth_dlss::PinnedInstall::open(&root)?;
        let _installation = instance::lock_install(&root)?;
        change()
    })())
}

#[tauri::command]
fn list_mod_profiles(state: State<'_, Launcher>) -> Reply<mods::profiles::Summary> {
    reply(mods::profiles::summary(&state.base))
}

#[tauri::command]
fn edit_mod_profile(
    state: State<'_, Launcher>,
    action: mods::profiles::Action,
    active: String,
) -> Reply<Config> {
    change_local_mod(&state, || {
        platform::ready(&state.base)?;
        mods::consent::revoke(&state.base)?;
        let config = Config::load(&state.base)?;
        mods::profiles::edit_local_checked(&state.base, config, action, &active)
    })
}

#[tauri::command]
fn check_mods_dir(config: Config, path: PathBuf) -> Reply<PathBuf> {
    reply(mods::validate_extra_dir(&config, &path))
}

#[tauri::command]
fn toggle_mod(state: State<'_, Launcher>, path: PathBuf, enabled: bool) -> Reply<PathBuf> {
    change_local_mod(&state, || {
        mods::consent::revoke(&state.base)?;
        mods::local::set_enabled(&state.base, &path, enabled)
    })
}

#[tauri::command]
async fn native_mod_status(app: AppHandle) -> Reply<mods::consent::Status> {
    async_runtime::spawn_blocking(move || {
        let state = app.state::<Launcher>();
        if !rebirth_native_mod_policy::build_id_valid(qa_pair::activation_id()) {
            return Ok(mods::consent::Status::unavailable());
        }
        if let Some(status) = reply(mods::consent::status_without_approval(&state.base))? {
            return Ok(status);
        }
        change_local_mod(&state, || mods::consent::status(&state.base))
    }).await.map_err(|error| error.to_string())?
}

#[tauri::command]
async fn preview_native_mods(app: AppHandle) -> Reply<mods::consent::Preview> {
    async_runtime::spawn_blocking(move || {
        let state = app.state::<Launcher>();
        change_local_mod(&state, || mods::consent::preview(&state.base))
    }).await.map_err(|error| error.to_string())?
}

#[tauri::command]
async fn confirm_native_mods(app: AppHandle, build_id: String, inventory_digest: String, accepted_risk: bool) -> Reply<()> {
    async_runtime::spawn_blocking(move || {
        let state = app.state::<Launcher>();
        change_local_mod(&state, || mods::consent::confirm(&state.base, &build_id, &inventory_digest, accepted_risk))
    }).await.map_err(|error| error.to_string())?
}

#[tauri::command]
fn revoke_native_mods(state: State<'_, Launcher>) -> Reply<()> {
    change_local_mod(&state, || mods::consent::revoke(&state.base))
}

#[tauri::command]
fn toggle_vise(state: State<'_, Launcher>, enabled: bool) -> Reply<()> {
    change_local_mod(&state, || {
        mods::consent::revoke(&state.base)?;
        mods::local::set_vise_enabled(&state.base, enabled)
    })
}

#[tauri::command]
fn toggle_vise_item(state: State<'_, Launcher>, kind: String, name: String, enabled: bool) -> Reply<()> {
    change_local_mod(&state, || {
        mods::consent::revoke(&state.base)?;
        mods::local::set_vise_item_enabled(&state.base, &kind, &name, enabled)
    })
}

#[tauri::command]
fn open_mods_folder(state: State<'_, Launcher>, kind: Option<String>) -> Reply<()> {
    change_local_mod(&state, || {
        let dir = match kind.as_deref().unwrap_or("default") {
            "default" => mods::local::open_target(&state.base)?,
            kind @ ("plugins" | "scripts") => mods::local::open_vise_target(&state.base, kind)?,
            _ => anyhow::bail!("Unknown local mods folder"),
        };
        rebirth::check(&dir)?;
        open_directory(&dir)
    })
}

fn open_directory(path: &Path) -> Result<()> {
    platform::open(path.as_os_str())
}

// Keep folder validation separate from opening Explorer.
fn logs_directory(base: &Path) -> Result<PathBuf> {
    let path = base.join("logs");
    rebirth::check(&path)?;
    ensure!(!path.exists() || path.is_dir(), "The logs path is not a directory.");
    Ok(path)
}

#[test]
fn logs_directory_is_local_absolute_and_read_only_to_resolve() {
    let temp = tempfile::tempdir().unwrap();
    assert!(logs_directory(Path::new(".")).is_err());
    let path = logs_directory(temp.path()).unwrap();
    assert_eq!(path, temp.path().join("logs"));
    assert!(!path.exists());
    fs::write(&path, b"sentinel").unwrap();
    assert!(logs_directory(temp.path()).is_err());
    assert_eq!(fs::read(path).unwrap(), b"sentinel");
}

#[tauri::command]
fn open_logs(state: State<'_, Launcher>) -> Reply<()> {
    let logs = reply(logs_directory(&state.base))?;
    if !logs.is_dir() {
        let _settings = settings_write(&state.settings_io)?;
        reply(fs::create_dir_all(&logs).context("Creating the logs folder"))?;
    }
    reply(open_directory(&logs))
}

#[tauri::command]
fn open_cache(path: PathBuf) -> Reply<()> {
    reply((|| {
        validate_path("cacheDir", &path)?;
        ensure!(path.is_dir(), "The cache folder does not exist yet. Prepare shaders first.");
        open_directory(&path)
    })())
}

#[test]
fn open_cache_rejects_missing_or_relative_paths_without_creating_them() {
    let temp = tempfile::tempdir().unwrap();
    let missing = temp.path().join("missing");
    assert!(open_cache(missing.clone()).is_err());
    assert!(!missing.exists());
    assert!(open_cache(PathBuf::from(".")).is_err());
}

/// The build's identity (`build.rs`), kept in the executable as
/// `VODKA-BUILD-ID:<id>;` for scripts/build-release.ps1 to check.
#[used]
static BUILD_ID: &str = concat!("VODKA-BUILD-ID:", env!("VODKA_BUILD_ID"), ";");

fn startup_failure(app: &AppHandle, error: anyhow::Error) {
    let message = format!("{error:#}");
    eprintln!("{message}");
    platform::startup_error(app, message);
}

#[tauri::command]
fn finish_close(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Launcher>,
) -> Result<bool, String> {
    if state.runner.busy() || !updater::begin_close() {
        return Ok(false);
    }
    window_state::flush_window(&window.as_ref().window());
    window.destroy().map_err(|error| error.to_string())?;
    Ok(true)
}

fn setup_launcher(app: &AppHandle) -> Result<()> {
    let base = rebirth::root()?;
    rebirth::check(&base.join("launcher-config.json"))?;
    app.manage(Launcher::new(base));
    instance::enter(app)?;
    // No legacy updater cleanup: never remove files beside this executable.
    let play = std::env::args_os().nth(1).is_some_and(|arg| arg == quick_play::ARG);
    quick_play::start(app, play)
}

fn embedded_context() -> tauri::Context<tauri::Wry> {
    tauri::generate_context!()
}

fn main() {
    // Before any DLL load: never pick up game mod proxies beside the launcher.
    #[cfg(windows)]
    platform::dll_search::restrict();
    // The authenticated worker's private candidate probe never starts the ordinary launcher.
    #[cfg(windows)]
    if let Some(result) = updater::run_health_requested(embedded_context) {
        if let Err(error) = result {
            eprintln!("{error:#}");
            std::process::exit(2);
        }
        return;
    }
    // Only the separately signed stable helper may enter bootstrap or
    // worker recovery. Malformed private invocations never reach normal UI.
    #[cfg(windows)]
    if let Some(result)=updater::run_bootstrap_requested(){
        if let Err(error)=result {
            eprintln!("{error:#}");
            std::process::exit(2);
        }
        return;
    }
    // The inherited Linux shell runs provisioning scripts. Its Rebirth port is not yet audited.
    if cfg!(target_os = "linux") { eprintln!("Vodka Rebirth foundation: Linux launcher is not enabled."); return; }
    // The narrow elevated helper of PC Setup, before any window or
    // single-instance forwarding.
    #[cfg(windows)]
    if std::env::args_os().nth(1).as_deref() == Some(platform::review::HELPER_ARG.as_ref()) {
        eprintln!("System modifications are disabled in this Vodka Rebirth foundation.");
        std::process::exit(2);
    }
    #[cfg(windows)]
    if std::env::args_os().nth(1).as_deref() == Some("--playtest-plan".as_ref()) {
        if let Err(error) = process::export_playtest_plan() {
            eprintln!("{error:#}");
            std::process::exit(2);
        }
        return;
    }
    #[cfg(all(target_os = "linux", not(test)))]
    if platform::lease::monitor_requested() {
        platform::lease::monitor().expect("Monitoring the runner lease");
        return;
    }
    #[cfg(all(target_os = "linux", not(test)))]
    if let Err(error) = platform::check_desktop() {
        eprintln!("{error}");
        std::process::exit(1);
    }
    #[cfg(all(target_os = "linux", not(test)))]
    platform::prefer_software_webview();
    // Keep the release identity in stripped ELF binaries under linker GC.
    #[cfg(target_os = "linux")]
    std::hint::black_box(concat!(
        "VODKA-SOURCE:", env!("VODKA_SOURCE_COMMIT"), ":", env!("CARGO_PKG_VERSION"), ";"
    ));
    std::hint::black_box(BUILD_ID);
    qa_pair::retain_marker();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            if let Err(error) = setup_launcher(app.handle()) {
                startup_failure(app.handle(), error);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event
                && (window.state::<Launcher>().runner.busy() || updater::busy())
            {
                api.prevent_close();
            }
            if matches!(event, WindowEvent::Destroyed) {
                window.state::<Launcher>().benchmark.stop();
            }
            window_state::event(window, event);
        })
        .invoke_handler({
            let dispatch: fn(tauri::ipc::Invoke<tauri::Wry>) -> bool = tauri::generate_handler![
            bootstrap,
            finish_close,
            platform::check_setup,
            hardware_info,
            pc_checks,
            nv_profile_preview,
            nv_profile_apply,
            check_update,
            previous_releases,
            install_update,
            displays::game_displays,
            check_path,
            select_state_root,
            launch_readiness,
            is_bundled_shader_dir,
            check_bundled_shaders,
            first_run::inspect_game_dir,
            save_config,
            edit_profile,
            export_profile,
            load_settings,
            load_vram_observed,
            playtime::playtime_seconds,
            playtime::reset_playtime,
            save_settings,
            load_bindings,
            save_bindings,
            reset_bindings,
            start_process,
            stop_process,
            benchmark_history,
            import_benchmark_package,
            open_benchmark_run,
            delete_benchmark_run,
            stop_benchmark,
            save_benchmark_report,
            diagnostics::build_diagnostics,
            diagnostics::copy_diagnostics,
            runtime_status,
            install_dlss_sr,
            install_official_runtime,
            experimental_runtime_status,
            experimental_activation_status,
            preview_experimental_activation,
            confirm_experimental_activation,
            revoke_experimental_activation,
            import_experimental_runtime,
            download_experimental_runtime,
            install_experimental_runtime,
            runtimes::open_runtime_folder,
            first_run::resolve_game_path,
            cancel_runtime_batch,
            find_saves,
            open_logs,
            open_cache,
            list_mods,
            list_mod_profiles,
            toggle_mod,
            toggle_vise,
            toggle_vise_item,
            edit_mod_profile,
            native_mod_status,
            preview_native_mods,
            confirm_native_mods,
            revoke_native_mods,
            open_mods_folder,
            shortcut::create_desktop_shortcut,
            shortcut::remove_desktop_shortcut,
            open_link,
            save_import::commands::preview_save_import,
            save_import::commands::import_save_slots,
            save_import::commands::current_saves,
            save_import::commands::list_save_backups,
            save_import::commands::backup_saves,
            save_import::commands::restore_saves,
            save_import::commands::open_saves_folder,
            ];
            move |invoke: tauri::ipc::Invoke<tauri::Wry>| {
                let result = match invoke.message.payload() {
                    tauri::ipc::InvokeBody::Json(payload) => foundation::request(invoke.message.command(), payload),
                    _ => Err("Unsupported Rebirth command payload".to_owned()),
                };
                if let Err(message) = result { invoke.resolver.reject(message); true } else { dispatch(invoke) }
            }
        })
        .run(embedded_context())
        .expect("Vodka Rebirth Launcher failed to start");
}

// Preserve existing installations without selecting a developer-specific drive
// on a new player's PC just because a folder happens to exist there.
#[cfg(any(windows, test))]
fn use_legacy_directory(dir: &Path, debug: bool) -> bool {
    dir.join("launcher-config.json").is_file() || (debug && dir.parent().is_some_and(Path::is_dir))
}

#[test]
fn release_only_reuses_an_existing_legacy_configuration() {
    let tmp = tempfile::tempdir().unwrap();
    let old = tmp.path().join("larp-launcher");
    assert!(use_legacy_directory(&old, true));
    assert!(!use_legacy_directory(&old, false));
    fs::create_dir(&old).unwrap();
    assert!(!use_legacy_directory(&old, false));
    fs::write(old.join("launcher-config.json"), b"{}").unwrap();
    assert!(use_legacy_directory(&old, false));
}

fn portable_directory(dir: &Path) -> bool {
    dir.join("launcher-config.json").is_file() || dir.join("vodka-portable.txt").is_file()
}

#[test]
fn portable_mode_accepts_a_marker_or_an_existing_configuration() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    assert!(!portable_directory(dir));
    let marker = dir.join("vodka-portable.txt");
    fs::write(&marker, b"").unwrap();
    assert!(portable_directory(dir));
    assert!(!dir.join("launcher-config.json").exists());
    fs::remove_file(&marker).unwrap();
    fs::create_dir(&marker).unwrap();
    assert!(!portable_directory(dir));
    fs::write(dir.join("launcher-config.json"), b"{}").unwrap();
    assert!(portable_directory(dir));
}

#[tauri::command]
fn benchmark_history(state: State<'_, Launcher>, cache_dir: PathBuf) -> benchmark::Overview {
    benchmark::overview(&state.base, &state.benchmark, &cache_dir)
}

/// Manual local package import. No path, URL or checksum crosses the WebView.
#[tauri::command]
async fn import_benchmark_package(app: AppHandle, state: State<'_, Launcher>) -> Reply<bool> {
    #[cfg(windows)]
    {
        use tauri_plugin_dialog::DialogExt;
        let state = state.inner().clone();
        async_runtime::spawn_blocking(move || {
            if state.runner.busy() || state.benchmark.active.load(Ordering::Acquire) {
                return Err("Stop the current operation before importing VIrage.".into());
            }
            let Some(file) = app.dialog().file()
                .set_title("Import reviewed local VIrage ZIP")
                .add_filter("ZIP", &["zip"])
                .blocking_pick_file()
            else { return Ok(false); };
            let source = file.into_path().map_err(|error| error.to_string())?;
            // The package importer checks every local path/handle and exact
            // bytes. Acquire the lease only after the picker closes, then
            // recheck busy state so a newly started game cannot race import.
            change_local_install(&state, "Stop the current operation before importing VIrage.", || {
                ensure!(!state.benchmark.active.load(Ordering::Acquire), "A benchmark is active");
                ensure!(source.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("zip")),
                    "Choose the reviewed VIrage ZIP archive");
                benchmark::import_local_package(&state.base, &source)?;
                Ok(true)
            })
        }).await.map_err(|error| error.to_string())?
    }
    #[cfg(not(windows))]
    { let _ = (app, state); Err("VIrage requires Windows".into()) }
}
#[tauri::command]
fn open_benchmark_run(state: State<'_, Launcher>, id: String) -> Reply<()> {
    reply(benchmark::run_directory(&state.base, &id).and_then(|dir| open_directory(&dir)))
}

#[tauri::command]
async fn delete_benchmark_run(state: State<'_, Launcher>, id: String) -> Reply<()> {
    let state = state.inner().clone();
    async_runtime::spawn_blocking(move || {
        let (_operation, _settings) =
            begin_operation(&state, "Another launcher operation is in progress")?;
        reply(benchmark::delete_run(&state.base, &id, &state.benchmark))
    })
    .await
    .map_err(|error| error.to_string())?
}

struct ActiveBenchmark<'a>(&'a benchmark::Control);

impl Drop for ActiveBenchmark<'_> {
    fn drop(&mut self) {
        self.0.active.store(false, Ordering::Release);
    }
}

#[test]
fn benchmark_unwind_clears_active() {
    let control = benchmark::Control::default();
    control.active.store(true, Ordering::Release);
    let result = std::panic::catch_unwind(|| {
        let _active = ActiveBenchmark(&control);
        panic!("runner stopped unexpectedly");
    });
    assert!(result.is_err());
    assert!(!control.active.load(Ordering::Acquire));
}

#[tauri::command]
async fn start_benchmark(
    state: State<'_, Launcher>,
    config: Config,
    request: benchmark::Request,
) -> Reply<()> {
    let state = state.inner().clone();
    async_runtime::spawn_blocking(move || {
        let (_operation, settings) =
            begin_operation(&state, "Another installation or update is already in progress")?;
        drop(settings);
        if state.runner.busy() {
            return Err("Close the game before starting VIrage.".into());
        }
        // The operation lock serializes starts and run deletion.
        let cancel = state.benchmark.reset();
        state.benchmark.active.store(true, Ordering::Release);
        let _active = ActiveBenchmark(&state.benchmark);
        reply(benchmark::run(&state.base, &config, &request, &cancel))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
fn stop_benchmark(state: State<'_, Launcher>) {
    state.benchmark.stop();
}

#[tauri::command]
async fn save_benchmark_report(app: AppHandle, png: Vec<u8>) -> Reply<bool> {
    use tauri_plugin_dialog::DialogExt;

    if !png.starts_with(b"\x89PNG\r\n\x1a\n") || png.len() > 16 * 1024 * 1024 {
        return Err("Invalid benchmark report image".into());
    }
    async_runtime::spawn_blocking(move || {
        let Some(file) = app
            .dialog()
            .file()
            .add_filter("PNG", &["png"])
            .set_file_name("vodka-virage-benchmark.png")
            .blocking_save_file()
        else {
            return Ok(false);
        };
        let path = file.into_path().map_err(|error| error.to_string())?;
        reply(settings::atomic_write(&path, &png))?;
        Ok(true)
    })
    .await
    .map_err(|error| error.to_string())?
}
