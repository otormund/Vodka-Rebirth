use super::*;

// umu probes our Wine Z: argument as a Unix path. Keep passing that argument
// for GE's stdout and exit status. Only clarify the exact probe for the
// verified core, without claiming that the guest has actually started.
#[cfg(target_os = "linux")]
fn proton_core(command: &Command) -> Option<PathBuf> {
    let value = |name: &str| command.get_envs().find(|(key, _)| *key == name)?.1;
    if value("VODKA_RUNNER")? != "proton" {
        return None;
    }
    Some(PathBuf::from(value("VODKA_EXPECTED_CORE")?))
}

#[cfg(target_os = "linux")]
fn clarify_umu_probe(line: &mut Line, core: &Path) {
    if line.source == "stderr"
        && let Some(path) = line.text.strip_prefix("WARNING: Executable not found: Z:")
        && core.is_absolute()
        && core.file_name().is_some_and(|name| name == "vodka.exe")
        && core.to_str().is_some_and(|native| native.replace('/', "\\") == path)
        && core.symlink_metadata().is_ok_and(|m| m.is_file())
        && File::open(core).is_ok()
    {
        line.text = "umu could not check the Wine path. The launcher verified vodka.exe on Linux.".into();
    }
}

const MAX_LAUNCHER_LOG_BYTES: u64 = 5 * 1024 * 1024;

fn open_launcher_log(logs: &Path) -> std::io::Result<File> {
    fs::create_dir_all(logs)?;
    let path = logs.join("launcher.log");
    if path
        .metadata()
        .is_ok_and(|meta| meta.len() > MAX_LAUNCHER_LOG_BYTES)
    {
        // Rename replaces the previous backup. If a reader blocks rotation,
        // keep appending to the existing log without losing either file.
        let _ = fs::rename(&path, logs.join("launcher.log.1"));
    }
    OpenOptions::new().create(true).append(true).open(path)
}

/// Warns in Logs before Play / Prepare Shaders when foreign
/// files (such as Victory/ReVictory or LarpCity shader packs) are mixed into
/// VODKA's `shader-replace/` folder.
pub(super) fn warn_foreign_shaders(config: &Config, root: &Path, output: &mut Output) {
    let Some(dir) = crate::pcsetup::resolve_shader_replace_dir(config, root) else {
        return;
    };
    let audit = crate::pcsetup::audit_shader_replace(&dir);
    if audit.foreign_files.is_empty() {
        return;
    }
    let marker = if audit.has_victory_marker {
        " (Victory / ReVictory shader pack detected)"
    } else {
        ""
    };
    output.note(format!(
        "Warning: found {} foreign file(s) in shader-replace{marker}. Foreign shader packs can cause missing pipelines or a black 3D world. Open System → Health → Remove foreign shaders to clean it.",
        audit.foreign_files.len(),
    ));
}

fn warn_shader_pack_mismatch(config: &Config, root: &Path, output: &mut Output) {
    if let Some(detail) = crate::pcsetup::shader_pack_warning(config, root, env!("VODKA_BUILD_ID")) {
        output.note(format!("Warning: {detail}"));
    }
}

pub(super) struct RunReport {
    pub(super) exit: ExitStatus,
    pub(super) pid: u32,
    pub(super) started: u64,
    pub(super) unknown_prepare: bool,
    pub(super) compatibility_mode: bool,
    pub(super) diagnostics: Diagnostics,
}

// Reserve the operation without holding the state mutex across setup, I/O
// or process waits. Early errors and worker completion both release it.
struct Operation(Runner);

impl Status {
    fn starting(kind: Kind) -> Self {
        Self {
            kind,
            active: true,
            message: String::new(),
            done: None,
            total: None,
            failed: false,
            cancelled: false,
            startup_error: None,
            crash: None,
            working_experimental_runtime: None,
        }
    }
}

impl Operation {
    // Consuming both the guard and status limits the worker to one final event.
    // Keep the slot reserved until that event has been published.
    fn finish(self, mut status: Status, message: String, emit: impl FnOnce(&Status)) {
        status.active = false;
        status.working_experimental_runtime = None;
        status.message = message;
        emit(&status);
    }
}

impl Drop for Operation {
    fn drop(&mut self) {
        *self.0.active.lock().unwrap() = Active::default();
    }
}

#[derive(Debug)]
struct Cancelled;
impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Operation canceled")
    }
}
impl std::error::Error for Cancelled {}

/// Ends the attempt as failed if its worker thread panics before ending it,
/// so the report does not show it still running.
struct EndOnPanic {
    history: Arc<Mutex<crate::diagnostics::History>>,
    attempt: u32,
    status_on_panic: Option<(AppHandle, Kind)>,
}

impl Drop for EndOnPanic {
    fn drop(&mut self) {
        if thread::panicking() {
            let why = "The launcher stopped this operation after an internal error.";
            self.history
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .end(
                    self.attempt,
                    crate::diagnostics::Outcome::Failed(why.into()),
                );
            if let Some((app, kind)) = &self.status_on_panic {
                let mut status = Status::starting(*kind);
                status.active = false;
                status.failed = true;
                status.message = why.into();
                let _ = app.emit("process-status", &status);
            }
        }
    }
}

/// Publish only transitions, not every heartbeat. Never persist proof.
fn set_working_experimental_runtime(output: &mut Output, lane: Option<&str>) {
    if output.status.working_experimental_runtime.as_deref() != lane {
        output.status.working_experimental_runtime = lane.map(str::to_owned);
        let _ = output.app.emit("process-status", &output.status);
    }
}

impl Runner {
    fn reserve(&self, kind: Kind) -> Result<Operation> {
        let mut active = self.active.lock().unwrap();
        ensure!(active.kind.is_none(), "An operation is already running");
        *active = Active {
            kind: Some(kind),
            cancelled: false,
        };
        Ok(Operation(self.clone()))
    }

    fn check_cancelled(&self) -> Result<()> {
        ensure!(!self.active.lock().unwrap().cancelled, Cancelled);
        Ok(())
    }

    pub fn busy(&self) -> bool {
        self.active.lock().unwrap().kind.is_some()
    }

    pub fn stop(&self) -> Result<()> {
        let mut active = self.active.lock().unwrap();
        if active.kind.is_some() {
            active.cancelled = true;
        }
        Ok(())
    }

    pub fn start(
        &self,
        app: AppHandle,
        base: &Path,
        config: Config,
        kind: Kind,
        changes: Values,
        quick_play: bool,
    ) -> Result<()> {
        let operation = self.reserve(kind)?;
        // Counted before any check, so an attempt that never started shows too.
        let attempt = self.history.lock().unwrap().begin(kind);
        let mut slot = Some(operation);
        let result = self.launch(
            &mut slot, attempt, app, base, config, kind, changes, quick_play,
        );
        if let Err(error) = &result {
            // Still reserved: no other attempt can begin before this one ends.
            self.end_before_launch(attempt, error);
        }
        drop(slot);
        result
    }

    /// Ends an attempt that stopped before its process ran. A Stop during the
    /// checks is not a failure, so the last failed attempt stays in the report.
    fn end_before_launch(&self, attempt: u32, error: &anyhow::Error) {
        let outcome = if error.is::<Cancelled>() {
            crate::diagnostics::Outcome::Stopped
        } else {
            crate::diagnostics::Outcome::Failed(format!("{error:#}"))
        };
        self.history.lock().unwrap().end(attempt, outcome);
    }

    #[allow(clippy::too_many_arguments)]
    fn launch(
        &self,
        slot: &mut Option<Operation>,
        attempt: u32,
        app: AppHandle,
        base: &Path,
        config: Config,
        kind: Kind,
        changes: Values,
        quick_play: bool,
    ) -> Result<()> {
        config.validate()?;
        crate::platform::ready(base)?;
        let mut config = config;
        let ctx = LaunchContext::new(&mut config, kind)?;
        let root = runtime_dir(&config.paths.larp_exe)?;
        let launcher = crate::shortcut::launcher_path(&app)?;
        let installation = crate::instance::lock_runner(&app, &root, &launcher)?;
        let verified_members = public_launch::pin_readiness(&config.paths.larp_exe)?;
        public_launch::validate_launch(&config, kind)?;
        let state_pins=crate::rebirth::pin_state_pair(base,&config.paths.data_dir,&config.paths.cache_dir,Some(&config.paths.game_dir))?;
        let native_selection = if kind == Kind::Play {
            crate::mods::consent::approved_launch(base, crate::qa_pair::activation_id())?
        } else {
            None
        };
        let hardware = crate::hardware::detect();
        let experimental_selection = if kind == Kind::Play {
            crate::experimental_activation::approved_launch(base, crate::qa_pair::activation_id(), &hardware)?
        } else {
            None
        };
        let vendor = hardware.vendor_id;
        let nvidia = configure_for_vendor(&mut config, kind, vendor)?;
        self.check_cancelled()?;
        let changes = if kind == Kind::Play { ctx.settings_changes(&config, changes) } else { Values::new() };
        let effective = settings::preview(&config.paths.data_dir, &changes)?;
        crate::experimental_activation::validate_settings(experimental_selection.as_ref(),&effective)?;
        let mut first = planned_public(&ctx,&config,&root,kind,&effective)?;
        self.check_cancelled()?;
        let overrides = if kind == Kind::Play {
            let saved = settings::save(&config.paths.data_dir, &changes)?;
            // A concurrent settings edit may have merged into the saved
            // values. Never spawn with a stale explicit frame-gen choice.
            if saved != effective {
                crate::experimental_activation::validate_settings(experimental_selection.as_ref(),&saved)?;
                first = planned_public(&ctx,&config,&root,kind,&saved)?;
            }
            Some(saved)
        } else {
            None
        };
        self.history
            .lock()
            .unwrap()
            .snapshot(attempt, &config.launch, overrides.as_ref());
        let log = open_launcher_log(&base.join("logs"))?;
        let mut output = Output {
            installation,
            app,
            log,
            history: self.history.clone(),
            status: Status::starting(kind),
            attempt,
        };
        let base = base.to_owned();
        let user_details: Option<std::ffi::OsString> = None;
        if gpu_details::apply(&mut first, kind, &config.launch, &base, user_details.as_deref()) {
            output.note("Light GPU crash details are on for this run (LARP_D3D12_DRED=hw) because an earlier one ended in a graphics failure. You can turn this off in Settings → Advanced.");
            output
                .history
                .lock()
                .unwrap()
                .adjusted(attempt, "LARP_D3D12_DRED=hw (after a graphics failure)");
        }
        let runner = self.clone();
        let operation = slot.take().expect("start reserved the operation");
        output.message(format!("Starting {}", kind.label()));
        let ends = EndOnPanic {
            history: self.history.clone(),
            attempt,
            status_on_panic: Some((output.app.clone(), kind)),
        };
        thread::spawn(move || {
            // Keep verified inputs immutable throughout this child lifetime.
            let _verified_members = verified_members;
            let _registered_state_pins=state_pins;
            // Dropped before the operation is released, even on a panic.
            let _ends = ends;
            output.note(format!(
                "{} • {}",
                kind.label(),
                config.paths.larp_exe.display()
            ));
            if quick_play
                && let Some(warning) = crate::quick_play::pairing_warning(&config.paths.larp_exe)
            {
                output.note(warning);
            }
            for line in crate::diagnostics::startup_gpu_lines(&hardware) {
                output.note(line);
            }
            for line in crate::diagnostics::startup_memory_lines(&hardware) {
                output.note(line);
            }
            // The selection owns no-write/no-delete file pins. Keep those
            // through process exit; the core independently verifies them.
            let result = runner.run(&ctx, first, &config, &root, nvidia, native_selection.as_ref(), experimental_selection.as_ref(), &mut output);
            set_working_experimental_runtime(&mut output, None);
            if kind == Kind::Play
                && config.launch.auto_minimize
                && let Some(window) = output.app.get_webview_window("main")
            {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
            let cancelled = runner.active.lock().unwrap().cancelled;
            // A signal delivery or wait error is a failure even after Stop.
            output.status.cancelled =
                cancelled && result.as_ref().err().is_none_or(|e| e.is::<Cancelled>());
            if kind == Kind::Play
                && !output.status.cancelled
                && result.as_ref().is_ok_and(|report| report.exit.success())
            {
                gpu_details::after_run(&base, &config.launch, user_details.as_deref(), None);
            }
            let message = if output.status.cancelled {
                if kind == Kind::Play {
                    "Game stopped".into()
                } else {
                    "Operation canceled".into()
                }
            } else {
                match result {
                    Ok(report)
                        if crate::platform::WRAPPED
                            && kind == Kind::Shaders
                            && report.diagnostics.preparation.cache_error =>
                    {
                        output.status.failed = true;
                        report
                            .diagnostics
                            .preparation
                            .outcome(&config.launch.prepare_mode)
                            .1
                    }
                    Ok(report) if report.exit.success() && report.compatibility_mode => {
                        "Shader translation finished in compatibility mode".into()
                    }
                    Ok(report)
                        if kind == Kind::Shaders
                            && report.exit.success()
                            && crate::platform::WRAPPED =>
                    {
                        let (failed, message) = report
                            .diagnostics
                            .preparation
                            .outcome(&config.launch.prepare_mode);
                        output.status.failed = failed;
                        message
                    }
                    Ok(report)
                        if (report.exit.success()
                            && report.diagnostics.preparation.incomplete())
                            || (report.exit.code() == Some(1)
                                && report.diagnostics.preparation.cache_error) =>
                    {
                        output.status.failed = true;
                        if let Some(total) = report.diagnostics.preparation.no_shaders {
                            output.status.done = Some(total);
                            output.status.total = Some(total);
                        }
                        "Shader preparation incomplete".into()
                    }
                    Ok(report) if report.exit.success() => format!("{} finished", kind.label()),
                    Ok(report) if kind == Kind::Profile && report.exit.code() == Some(3) => {
                        "NVIDIA shader profile needs no changes".into()
                    }
                    Ok(report) => {
                        output.status.failed = true;
                        if kind == Kind::Profile && report.exit.code() == Some(2) {
                            "NVIDIA shader profile requires administrator rights".into()
                        } else {
                            let (message, startup_error, mut crash) =
                                diagnose_exit(kind, &report, &root, &config.paths.data_dir, vendor);
                            if let Some(crash) = &mut crash
                                && gpu_details::after_run(
                                    &base,
                                    &config.launch,
                                    user_details.as_deref(),
                                    Some(crash.id),
                                )
                            {
                                crash.details_follow();
                            }
                            output.status.startup_error = startup_error;
                            output.status.crash = crash;
                            if let Some(hint) =
                                report.diagnostics.archive_hint(kind, report.exit.code())
                            {
                                output.note(message);
                                hint.to_owned()
                            } else {
                                message
                            }
                        }
                    }
                    Err(error) => {
                        output.status.failed = true;
                        format!("{error:#}")
                    }
                }
            };
            output.note(&message);
            let outcome = if output.status.cancelled {
                crate::diagnostics::Outcome::Stopped
            } else if output.status.failed {
                crate::diagnostics::Outcome::Failed(message.clone())
            } else {
                crate::diagnostics::Outcome::Finished
            };
            output.history.lock().unwrap().end(attempt, outcome);
            operation.finish(output.status, message, |status| {
                let _ = output.app.emit("process-status", status);
            });
        });
        Ok(())
    }

    fn run(
        &self,
        ctx: &LaunchContext,
        mut first: Command,
        config: &Config,
        root: &Path,
        _nvidia: bool,
        native_selection: Option<&crate::rebirth_native_mod_policy::Selection>,
        experimental_selection: Option<&crate::rebirth_experimental_policy::Selection>,
        output: &mut Output,
    ) -> Result<RunReport> {
        let kind = output.status.kind;
        if kind == Kind::Play {
            let bindings = &config.paths.bindings;
            if !bindings.as_os_str().is_empty() && !bindings.exists() {
                output.note(format!(
                    "Saved key bindings file {} is missing. Using default bindings location.",
                    bindings.display()
                ));
            }
            // No NVIDIA profile writes or elevation during startup.
        }
        let report = self.execute(
            first,
            output,
            kind == Kind::Play && config.launch.auto_minimize,
            native_selection,
            experimental_selection,
        )?;
        Ok(report)
    }

    pub(super) fn should_translate(
        &self,
        kind: Kind,
        report: &RunReport,
        mode: &str,
    ) -> Result<bool> {
        if kind != Kind::Shaders || report.exit.success() || self.active.lock().unwrap().cancelled {
            return Ok(false);
        }
        if report.diagnostics.preparation.console_rejected {
            anyhow::bail!(
                "The selected vodka.exe is from an older release that does not support --console. Choose the bundled vodka.exe in Settings → Launcher → Folders → Vodka Rebirth core."
            );
        }
        if report.unknown_prepare {
            ensure!(
                mode != "balanced",
                "Balanced requires a newer Vodka Rebirth core. Update or choose Fast or Full."
            );
        }
        Ok(report.unknown_prepare)
    }

    fn execute(
        &self,
        mut command: Command,
        output: &mut Output,
        minimize_window: bool,
        native_selection: Option<&crate::rebirth_native_mod_policy::Selection>,
        experimental_selection: Option<&crate::rebirth_experimental_policy::Selection>,
    ) -> Result<RunReport> {
        self.check_cancelled()?;
        let started = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        #[cfg(target_os = "linux")]
        let core = proton_core(&command);
        let community_pins = public_launch::sanitize_command(&mut command, &output.app.state::<crate::Launcher>().base, output.status.kind, native_selection, experimental_selection)?;
        let mut proof = experimental_proof::prepare(
            &mut command, output.status.kind, native_selection.is_some() || !community_pins.is_empty(), experimental_selection.map(|selection| selection.lane),
        )?;
        let mut running = crate::platform::RunningChild::spawn(command, &mut output.installation)?;
        let mut playtime = crate::playtime::Session::start(
            &output.app.state::<crate::Launcher>().base,
            output.status.kind,
            crate::platform::WRAPPED,
            Instant::now(),
        );
        // The Unix wrapper's PID cannot identify a guest crash record.
        let pid = if !crate::platform::WRAPPED {
            running.child.id()
        } else {
            0
        };
        let stdout = running.child.stdout.take().unwrap();
        let stderr = running.child.stderr.take().unwrap();

        if output.status.kind == Kind::Play {
            output.message(if !crate::platform::WRAPPED {
                "Game running"
            } else {
                "Starting the Linux runner"
            });
            if !crate::platform::WRAPPED
                && minimize_window
                && let Some(window) = output.app.get_webview_window("main")
            {
                let _ = window.minimize();
            }
        } else if output.status.kind == Kind::Profile {
            output.message("Applying NVIDIA shader profile");
        } else if !output.status.message.starts_with("Translating") {
            output.message("Preparing shaders");
        }
        let (send, receive) = mpsc::sync_channel(256);
        let error_send = send.clone();
        thread::spawn(move || read_process_lines(stdout, "stdout", send));
        thread::spawn(move || read_process_lines(stderr, "stderr", error_send));
        let mut unknown_prepare = false;
        let mut diagnostics = Diagnostics::default();
        let mut guest_started = false;
        let mut log_file: Option<PathBuf> = None;
        let mut exit = None;
        let mut disconnected = false;
        let mut exited_at = None;
        while exit.is_none() || !disconnected {
            let mut records = Vec::new();
            match receive.recv_timeout(Duration::from_millis(60)) {
                Ok(line) => records.push(line),
                Err(mpsc::RecvTimeoutError::Disconnected) => disconnected = true,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            for _ in 0..255 {
                match receive.try_recv() {
                    Ok(line) => records.push(line),
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
            let mut lines = Vec::new();
            let mut proof_records = Vec::new();
            for record in records {
                if experimental_proof::is_reserved_record(&record.line) {
                    if proof.is_some() {
                        proof_records.push(record);
                    }
                } else {
                    lines.push(record.line);
                }
            }
            let mut update = None;
            for line in &mut lines {
                #[cfg(target_os = "linux")]
                if let Some(core) = &core {
                    clarify_umu_probe(line, core);
                }
                let lower = line.text.to_ascii_lowercase();
                if crate::platform::WRAPPED
                    && !guest_started
                    && output.status.kind == Kind::Play
                    && (lower.contains("larp_gpu::") || lower.contains("larp_loader::"))
                {
                    guest_started = true;
                    if let Some(session) = &mut playtime {
                        session.guest_started(Instant::now());
                    }
                    output.message("Game running");
                    if minimize_window && let Some(window) = output.app.get_webview_window("main") {
                        let _ = window.minimize();
                    }
                }
                diagnostics.observe(output.status.kind, line, &lower);
                if crate::platform::WRAPPED && output.status.kind == Kind::Shaders {
                    if log_file.is_none()
                        && let Some(path) = line.text.strip_prefix("VODKA log: ")
                    {
                        let trimmed = path.trim();
                        if !trimmed.is_empty() {
                            log_file = Some(PathBuf::from(trimmed));
                        }
                    }
                    diagnostics.preparation.combined(line);
                }
                unknown_prepare |= unsupported_preparation(&lower);
                if output.status.kind == Kind::Shaders {
                    if let Some((done, total)) = progress(&line.text) {
                        output.status.done = Some(done);
                        output.status.total = Some(total);
                        update = Some(line.text.clone());
                    } else if lower.starts_with("containers ") || lower.starts_with("programs ") {
                        update = Some(line.text.clone());
                    }
                }
            }
            if !lines.is_empty() {
                output.lines(&lines);
            }
            if let Some(message) = update {
                output.message(message);
            }
            if exit.is_none() {
                let cancelled = self.active.lock().unwrap().cancelled;
                let polled = running.poll(cancelled);
                // Finish at the last poll, before draining inherited pipes or returning an error.
                if let Some(session) = &mut playtime
                    && session.observe(Instant::now(), &polled)
                {
                    let _ = output.app.emit("playtime-changed", ());
                }
                exit = match polled {
                    Ok(status) => status,
                    Err(error) => {
                        // A failed signal must surface promptly. Keep a reaper
                        // even when the runner outlives the operation.
                        thread::spawn(move || {
                            let _ = running.child.wait();
                        });
                        set_working_experimental_runtime(output, None);
                        return Err(error);
                    }
                };
                if exit.is_some() {
                    output.installation.reaped();
                    exited_at = Some(Instant::now());
                }
            }
            // Poll the actual child before accepting a heartbeat, even if
            // inherited pipes retain records after exit. Stop clears proof
            // during the close grace period, not when the child finally exits.
            if let Some(proof) = &mut proof {
                let now = Instant::now();
                let active = self.active.lock().unwrap();
                let live = exit.is_none() && !disconnected && !active.cancelled;
                if live {
                    for record in &proof_records {
                        proof.observe(record, now);
                    }
                }
                set_working_experimental_runtime(output, proof.working(now, live));
            }
            if lines.is_empty()
                && exited_at.is_some_and(|time| time.elapsed() > Duration::from_secs(1))
            {
                break;
            }
            if disconnected && exit.is_none() {
                thread::sleep(Duration::from_millis(60));
            }
        }
        if crate::platform::WRAPPED
            && output.status.kind == Kind::Shaders
            && let Some(path) = log_file.as_deref()
        {
            diagnostics.preparation.observe_log_file(path, started);
        }
        Ok(RunReport {
            exit: exit.unwrap(),
            pid,
            started,
            unknown_prepare,
            compatibility_mode: false,
            diagnostics,
        })
    }
}

#[cfg(target_os = "linux")]
#[test]
fn umu_probe_requires_the_exact_readable_proton_core() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Games & Tools");
    fs::create_dir(&root).unwrap();
    let core = root.join("vodka.exe");
    let mut command = Command::new("bash");
    command.env("VODKA_EXPECTED_CORE", &core).env("VODKA_RUNNER", "wine");
    assert!(proton_core(&command).is_none());
    command.env("VODKA_RUNNER", "proton");
    assert_eq!(proton_core(&command).as_ref(), Some(&core));
    let warning = format!(
        "WARNING: Executable not found: Z:{}",
        core.to_str().unwrap().replace('/', "\\")
    );
    let check = |source, text: &str| {
        let mut line = Line { source, text: text.into() };
        clarify_umu_probe(&mut line, &core);
        line.text
    };
    assert_eq!(check("stderr", &warning), warning);
    fs::write(&core, b"fixture").unwrap();
    assert!(check("stderr", &warning).contains("verified vodka.exe"));
    assert_eq!(check("stdout", &warning), warning);
    for other in [
        warning.replace("Games", "Other"),
        format!("{warning}.bak"),
        format!("title said: {warning}"),
    ] {
        assert_eq!(check("stderr", &other), other);
    }
    fs::remove_file(&core).unwrap();
    std::os::unix::fs::symlink("/dev/null", &core).unwrap();
    assert_eq!(check("stderr", &warning), warning);
}

#[test]
fn oversized_launcher_log_replaces_the_previous_backup_before_append() {
    let temp = tempfile::tempdir().unwrap();
    let logs = temp.path().join("logs");
    fs::create_dir(&logs).unwrap();
    File::create(logs.join("launcher.log"))
        .unwrap()
        .set_len(MAX_LAUNCHER_LOG_BYTES + 1)
        .unwrap();
    let backup = logs.join("launcher.log.1");
    fs::write(&backup, b"previous backup").unwrap();
    open_launcher_log(&logs)
        .unwrap()
        .write_all(b"new session")
        .unwrap();
    assert_eq!(
        fs::metadata(backup).unwrap().len(),
        MAX_LAUNCHER_LOG_BYTES + 1
    );
    assert_eq!(fs::read(logs.join("launcher.log")).unwrap(), b"new session");
}

#[test]
fn launcher_log_at_or_below_the_limit_is_preserved() {
    let temp = tempfile::tempdir().unwrap();
    let logs = temp.path();
    for size in [1, MAX_LAUNCHER_LOG_BYTES] {
        File::create(logs.join("launcher.log"))
            .unwrap()
            .set_len(size)
            .unwrap();
        open_launcher_log(logs).unwrap().write_all(b"!").unwrap();
        assert_eq!(
            fs::metadata(logs.join("launcher.log")).unwrap().len(),
            size + 1
        );
        assert!(!logs.join("launcher.log.1").exists());
    }
}

#[test]
fn failed_rotation_still_appends_to_the_launcher_log() {
    let temp = tempfile::tempdir().unwrap();
    let logs = temp.path();
    File::create(logs.join("launcher.log"))
        .unwrap()
        .set_len(MAX_LAUNCHER_LOG_BYTES + 1)
        .unwrap();
    fs::create_dir(logs.join("launcher.log.1")).unwrap();
    open_launcher_log(logs).unwrap().write_all(b"!").unwrap();
    assert_eq!(
        fs::metadata(logs.join("launcher.log")).unwrap().len(),
        MAX_LAUNCHER_LOG_BYTES + 2
    );
}

#[test]
fn a_cancelled_reservation_does_not_cancel_the_next_operation() {
    let runner = Runner::default();
    let guard = runner.reserve(Kind::Shaders).unwrap();
    assert!(runner.reserve(Kind::Play).is_err());
    runner.stop().unwrap();
    assert!(runner.check_cancelled().is_err());
    assert!(runner.busy());
    drop(guard);
    runner.stop().unwrap();
    let _next = runner.reserve(Kind::Play).unwrap();
    assert!(runner.check_cancelled().is_ok());
}

#[test]
fn a_stop_during_the_checks_keeps_the_last_failed_attempt() {
    let temp = tempfile::tempdir().unwrap();
    let runner = Runner::default();
    let report = |runner: &Runner| {
        let history = runner.history.lock().unwrap();
        crate::diagnostics::report_for_tests(&Config::default(), temp.path(), &history)
    };
    let mut launch = Config::default().launch;
    launch.console = "series-x".into();
    {
        let mut history = runner.history.lock().unwrap();
        let first = history.begin(Kind::Play);
        history.snapshot(first, &launch, None);
        let crashed = "The graphics driver stopped responding.".into();
        history.end(first, crate::diagnostics::Outcome::Failed(crashed));
    }

    // Stop lands while the next Play is still being checked.
    let operation = runner.reserve(Kind::Play).unwrap();
    let second = runner.history.lock().unwrap().begin(Kind::Play);
    runner.stop().unwrap();
    runner.end_before_launch(second, &runner.check_cancelled().unwrap_err());
    drop(operation);
    let text = report(&runner);
    assert!(text.contains("Latest attempt: #2 Play, started "));
    assert!(text.contains(", stopped from the launcher\n"));
    assert!(text.contains("Last failed attempt: #1 Play, "));
    assert!(text.contains("failed: The graphics driver stopped responding.\n"));
    assert!(text.contains("  Launch settings: as current except console=\"series-x\"\n"));

    // A real error before the process starts is still a failure.
    let operation = runner.reserve(Kind::Play).unwrap();
    let third = runner.history.lock().unwrap().begin(Kind::Play);
    runner.end_before_launch(third, &anyhow::anyhow!("Saving settings: denied"));
    drop(operation);
    let text = report(&runner);
    assert!(text.contains(", failed: Saving settings: denied\n"));
    assert!(text.contains("Latest attempt: #3 Play, ") && !text.contains("#1 Play"));
}

#[test]
fn a_worker_panic_ends_its_attempt_as_failed() {
    let temp = tempfile::tempdir().unwrap();
    let runner = Runner::default();
    let attempt = runner.history.lock().unwrap().begin(Kind::Play);
    // A worker that ends normally leaves the outcome to its own end.
    drop(EndOnPanic {
        history: runner.history.clone(),
        attempt,
        status_on_panic: None,
    });
    let ends = EndOnPanic {
        history: runner.history.clone(),
        attempt,
        status_on_panic: None,
    };
    let worker = thread::spawn(move || {
        let _ends = ends;
        panic!("worker bug");
    });
    assert!(worker.join().is_err());
    // The panic ended it; a later end does not change that.
    let later = crate::diagnostics::Outcome::Finished;
    runner.history.lock().unwrap().end(attempt, later);
    let history = runner.history.lock().unwrap();
    let text = crate::diagnostics::report_for_tests(&Config::default(), temp.path(), &history);
    let failed = ", failed: The launcher stopped this operation after an internal error.\n";
    assert!(text.contains("Latest attempt: #1 Play, ") && text.contains(failed));
    assert!(!text.contains("still running") && !text.contains(", finished"));
}

#[test]
fn terminal_event_precedes_release_even_after_stop() {
    let runner = Runner::default();
    for cancelled in [false, true] {
        let guard = runner.reserve(Kind::Play).unwrap();
        let mut status = Status::starting(Kind::Play);
        assert!(status.working_experimental_runtime.is_none());
        status.working_experimental_runtime = Some("dlss-nr".into());
        if cancelled {
            runner.stop().unwrap();
        }
        status.cancelled = runner.active.lock().unwrap().cancelled;
        let mut events = Vec::new();
        guard.finish(status, "finished".into(), |s| {
            assert!(runner.busy());
            assert!(runner.reserve(Kind::Shaders).is_err());
            events.push(serde_json::to_value(s).unwrap());
        });
        assert!(!runner.busy());
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["active"], false);
        assert_eq!(events[0]["cancelled"], cancelled);
        assert_eq!(events[0]["message"], "finished");
        assert_eq!(events[0]["workingExperimentalRuntime"], serde_json::Value::Null);
    }
}
