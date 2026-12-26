use super::*;
use config::GAME_EXE;
#[cfg(windows)]
use config::Paths;
use serde_json::{Value, json, to_value};
use std::{env, process::Command};

// Another test can fork while fs::copy still has the fixture open for writing.
// On Linux ETXTBSY lasts only until that unrelated child reaches exec. Retry
// just the failed spawn, never a test that actually started.
pub(crate) fn start_fixture<T>(mut start: impl FnMut() -> std::io::Result<T>) -> T {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match start() {
            Err(error) if cfg!(target_os = "linux")
                && error.kind() == std::io::ErrorKind::ExecutableFileBusy
                && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            result => return result.unwrap(),
        }
    }
}

// Config discovery reads current_exe, cwd and environment. Run just this test
// beside fixture files so parallel tests never see a modified environment.
pub(crate) fn isolated(setup: impl FnOnce(&mut Command, &Path), check: impl FnOnce(&Path)) {
    const FIXTURE: &str = "VODKA_LAUNCHER_CONTRACT_FIXTURE";
    if let Some(root) = env::var_os(FIXTURE) {
        let root = PathBuf::from(root);
        assert_eq!(
            env::current_exe().unwrap(),
            root.join("install/launcher.exe")
        );
        check(&root);
        return;
    }

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("install")).unwrap();
    fs::create_dir(root.join("work")).unwrap();
    let exe = root.join("install/launcher.exe");
    fs::copy(env::current_exe().unwrap(), &exe).unwrap();
    let mut child = Command::new(exe);
    child.current_dir(root.join("work")).env(FIXTURE, root);
    for (key, _) in env::vars_os() {
        if key
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("LARP_")
        {
            child.env_remove(key);
        }
    }
    setup(&mut child, root);
    child.args(["--exact", std::thread::current().name().unwrap()]);
    let output = start_fixture(|| child.output());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

// Override the OS data location only in a child test harness, never in parallel tests or on the host.
pub(crate) fn isolated_rebirth(setup: impl FnOnce(&mut Command, &Path), check: impl FnOnce(&Path)) {
    isolated(|child, root| {
        child.env("LOCALAPPDATA", root).env("XDG_DATA_HOME", root);
        setup(child, root);
    }, |root| {
        let base = root.join(crate::rebirth::ID);
        assert_eq!(crate::rebirth::root().unwrap(), base);
        fs::create_dir_all(&base).unwrap();
        check(&base);
    });
}

#[test]
fn rebirth_header_links_have_only_the_fixed_destinations() {
    let link = |name: &str| {
        COMMUNITY_LINKS
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, url)| *url)
    };
    assert_eq!(
        link("website"),
        Some("https://github.com/otormund/Vodka-Rebirth")
    );
    assert_eq!(link("fluxer"), Some("https://fluxer.gg/jyIFsqFi"));
    assert_eq!(link("releases"), Some("https://github.com/otormund/Vodka-Rebirth/releases"));
    assert_eq!(link("kofi"), None);
    for unknown in [
        "",
        "Website",
        "website/",
        "https://github.com/otormund/Vodka-Rebirth",
    ] {
        assert_eq!(link(unknown), None, "{unknown}");
    }
}

#[test]
fn rebirth_header_links_pass_the_foundation_gate_without_widening_it() {
    isolated_rebirth(|_, _| {}, |_| {
        for name in ["sdk-license", "nvidia-driver", "website", "fluxer", "releases", "report-issue"] {
            assert!(
                foundation::request("open_link", &json!({"name": name})).is_ok(),
                "{name}"
            );
        }
        for name in [
            "kofi",
            "larpcity-releases",
            "virage",
            "",
            "Website",
            "website/",
            "releases/",
            "https://github.com/otormund/Vodka-Rebirth",
            "https://github.com/otormund/Vodka-Rebirth/releases",
            "https://fluxer.gg/jyIFsqFi",
            "https://example.com/",
        ] {
            assert!(
                foundation::request("open_link", &json!({"name": name})).is_err(),
                "{name}"
            );
        }
        for malformed in [
            json!({}),
            json!({"name": null}),
            json!({"name": 7}),
            json!({"url": "https://example.com/"}),
            json!({"name":"releases","url":"https://example.com/"}),
            json!({"name":"report-issue","url":"https://example.com/"}),
            json!({"name":"report-issue","logs":"private"}),
        ] {
            assert!(foundation::request("open_link", &malformed).is_err(), "{malformed}");
        }
    });
}

#[test]
fn rebirth_shortcut_commands_are_explicit_and_no_argument_only() {
    let source = include_str!("main.rs");
    let dispatch = source.split("tauri::generate_handler![").nth(1).unwrap().split("];").next().unwrap();
    for command in ["create_desktop_shortcut", "remove_desktop_shortcut"] {
        assert!(dispatch.lines().any(|line| line.trim() == format!("shortcut::{command},")), "{command} not registered");
        assert_eq!(foundation::request(command, &json!({})).is_ok(), cfg!(windows));
        for payload in [json!(null), json!([]), json!({"target":"C:/other.exe"}), json!({"name":"VODKA.lnk"})] {
            assert!(foundation::request(command, &payload).is_err(), "{payload}");
        }
    }
}

#[cfg(windows)]
#[test]
fn rebirth_dlss_manual_request_is_exact_and_other_provisioning_stays_disabled() {
    isolated_rebirth(|_, _| {}, |base| {
        let root = base.join("install");
        fs::create_dir(&root).unwrap();
        let exe = root.join("vodka.exe");
        fs::write(&exe, b"fixture").unwrap();
        let accepted = json!({"larpExe":exe, "licenseAccepted":true});
        assert!(foundation::request("install_dlss_sr", &accepted).is_ok());
        for payload in [
            json!({}),
            json!({"larpExe":exe}),
            json!({"larpExe":exe,"licenseAccepted":false}),
            json!({"larpExe":exe,"licenseAccepted":"true"}),
            json!({"larpExe":"","licenseAccepted":true}),
            json!({"larpExe":base.join("old/vodka.exe"),"licenseAccepted":true}),
            json!({"larpExe":exe,"licenseAccepted":true,"id":"dlss-rr"}),
            json!({"larpExe":exe,"licenseAccepted":true,"automatic":false}),
            json!({"larpExe":exe,"licenseAccepted":true,"batch":null}),
            json!({"larpExe":exe,"licenseAccepted":true,"url":"https://example.com"}),
            json!({"larpExe":exe,"licenseAccepted":true,"config":{"paths":{}}}),
            json!(null),
            json!([]),
        ] {
            assert!(foundation::request("install_dlss_sr", &payload).is_err(), "{payload}");
        }
        for command in [
            "install_runtimes", "begin_runtime_batch", "import_runtime", "install_update",
            "check_update", "previous_releases", "install_compiler_ipc", "check_mod_update",
            "pc_fix", "pc_setup_preview", "pc_setup_apply",
        ] {
            assert!(foundation::request(command, &accepted).is_err(), "{command}");
        }
        assert!(foundation::request("open_link", &json!({"name":"dlss-license"})).is_ok());
        assert!(foundation::request("open_link", &json!({"name":"https://github.com/NVIDIA/DLSS"})).is_err());
    });
}

#[test]
fn rebirth_dlss_registers_only_the_dedicated_install_and_fixed_license_link() {
    let source = include_str!("main.rs");
    let dispatch = source.split("tauri::generate_handler![").nth(1).unwrap().split("];").next().unwrap();
    assert!(dispatch.lines().any(|line| line.trim() == "install_dlss_sr,"));
    for disabled in ["install_runtimes", "begin_runtime_batch", "import_runtime",
        "install_compiler_ipc", "check_mod_update"] {
        assert!(!dispatch.lines().any(|line| line.trim() == format!("{disabled},")), "{disabled}");
    }
    assert_eq!(COMMUNITY_LINKS.iter().find(|(name, _)| *name == "dlss-license").map(|(_, url)| *url),
        Some("https://github.com/NVIDIA/DLSS/blob/9981c6350dc58c0ce21f024fd65e31e851c31689/LICENSE.txt"));
}

#[test]
fn rebirth_update_registers_metadata_and_explicit_forward_only() {
    let source = include_str!("main.rs");
    let dispatch = source.split("tauri::generate_handler![").nth(1).unwrap().split("];").next().unwrap();
    for command in ["check_update", "previous_releases"] {
        assert!(dispatch.lines().any(|line| line.trim() == format!("{command},")), "{command}");
        assert_eq!(foundation::request(command, &json!({})).is_ok(), cfg!(windows), "{command}");
        for payload in [json!(null), json!([]), json!({"url":"https://example.com"}), json!({"tag":"v0.0.1"}), json!({"larpExe":""}), json!({"automatic":true})] {
            assert!(foundation::request(command, &payload).is_err(), "{command}: {payload}");
        }
    }
    assert!(dispatch.lines().any(|line| line.trim() == "install_update,"));
    let digest = "a".repeat(64);
    assert_eq!(foundation::request("install_update", &json!({"tag":"v0.0.2","manifestSha256":digest})).is_ok(), cfg!(windows));
    for payload in [
        json!({}), json!(null), json!([]),
        json!({"tag":"v0.0.2"}),
        json!({"tag":"v0.0.2","manifestSha256":"a"}),
        json!({"tag":"v0.0.2","manifestSha256":"0".repeat(64)}),
        json!({"tag":"v0.0.2","manifestSha256":"A".repeat(64)}),
        json!({"tag":"v0.0.02","manifestSha256":digest}),
        json!({"tag":"v0.0.2-beta","manifestSha256":digest}),
        json!({"tag":"v0.0.2","manifestSha256":digest,"larpExe":"other.exe"}),
        json!({"tag":"v0.0.2","manifestSha256":digest,"automatic":true}),
        json!({"tag":"v0.0.2","manifestSha256":digest,"url":"https://example.com"}),
    ] {
        assert!(foundation::request("install_update", &payload).is_err(), "{payload}");
    }
    for command in ["install_runtimes", "begin_runtime_batch", "import_runtime", "check_mod_update"] {
        assert!(!dispatch.lines().any(|line| line.trim() == format!("{command},")), "{command}");
        assert!(foundation::request(command, &json!({})).is_err(), "{command}");
    }
}

#[test]
fn rebirth_update_wire_separates_configured_check_from_install_readiness() {
    isolated_rebirth(|_, _| {}, |base| {
        let config = Config::initial(base);
        let wire = to_value(platform::capabilities(base, &config)).unwrap();
        assert_eq!(wire["updateMode"], if cfg!(windows) { "automatic" } else { "manual" });
        assert!(wire["updateConfigured"].is_boolean());
        if include_str!("updater/update-public-key.hex").trim().is_empty() || !cfg!(windows) {
            assert_eq!(wire["updateConfigured"], false);
            assert!(platform::authorize_update_check().is_err());
        }
        assert_eq!(wire["updateInstallReady"], false);
        if cfg!(windows) { assert_eq!(wire["archive"], "vodka-rebirth-win64.zip"); }
        assert!(platform::authorize_update().is_err());
    });
}

#[test]
fn rebirth_health_registers_diagnosis_but_not_pc_mutators() {
    let source = include_str!("main.rs");
    let dispatch = source.split("tauri::generate_handler![").nth(1).unwrap().split("];" ).next().unwrap();
    let commands = dispatch.split(',').map(str::trim).collect::<Vec<_>>();
    assert!(commands.contains(&"pc_checks"), "System Health diagnosis is missing from IPC");
    for command in ["pc_fix", "pc_setup_preview", "pc_setup_apply"] {
        assert!(!commands.contains(&command), "{command}");
        assert!(foundation::request(command, &json!({})).is_err(), "{command}");
    }
}

#[test]
#[cfg(windows)]
fn empty_config_has_the_windows_wire_defaults() {
    let mut defaults: serde_json::Value = serde_json::from_str(
        r#"{
        "activeProfile": "Default", "profiles": {},
        "rainFixDefaultV090": true,
        "language": "auto",
        "rememberWindowState": true,
        "theme": {"preset": "ember", "colors": {}},
        "paths": {
            "gameDir": "", "larpExe": "", "dataDir": "", "cacheDir": "",
            "bindings": "", "shaderReplace": "", "modsDir": ""
        },
        "launch": {
            "console": "series-s", "resolution": "default", "skipIntro": true,
            "streamBudget": null, "cardBudget": null, "keptMipsMb": null,
            "ultimateEdition": false, "viceCityPack": false,
            "dlssPreset": "default", "rrPreset": "auto", "dlssInt8": "off", "rt": "hardware", "mipBias": null,
            "subrenderWorkers": 0, "lazyPipelines": false, "prepareMode": "full",
            "hidePipelineBanner": false, "autoMinimize": true, "autoRuntimes": false,
            "gameLanguage": "auto", "ultrawide": false, "noLetterbox": false, "disableNativeMods": true,
            "allowTearing": true, "vsync": false, "asyncCompute": true,
            "steadierSound": false, "weatherFix": false, "rainFix": true, "gpuCrashDiagnostics": false,
            "gpuCrashAuto": true,
            "dsInput": "auto", "dsTriggers": true, "dsTriggerStrength": "strong",
            "dsLightbar": "dynamic", "dsHaptics": true, "dstorageCacheGb": null,
            "useMfgUnlocker": false, "mfgUnlocker": "",
            "gameDisplay": "last", "gameDisplayName": ""
        }
    }"#,
    )
    .unwrap();
    assert_eq!(to_value(Config::default()).unwrap(), defaults);
    // Deserializing a legacy file leaves the migration pending until Config::load.
    defaults["rainFixDefaultV090"] = json!(false);
    assert_eq!(
        to_value(serde_json::from_str::<Config>("{}").unwrap()).unwrap(),
        defaults
    );
}

#[cfg(windows)]
#[test]
fn initial_paths_ignore_legacy_dirs_files_and_inherited_settings() {
    isolated(|child, root| {child.env("LARP_GAME_DIR", root.join("work")).env("LARP_DATA_DIR",root.join("old-data")).env("LARP_CACHE_DIR",root.join("old-cache"));}, |root| {
        let base=root.join("rebirth");let game=root.join("work");
        fs::write(game.join(GAME_EXE), b"fixture").unwrap();fs::write(game.join("vodka.exe"), b"legacy").unwrap();
        let initial=Config::initial(&base);assert!(initial.paths.game_dir.as_os_str().is_empty());assert!(initial.paths.larp_exe.as_os_str().is_empty());
        assert_eq!(initial.paths.data_dir,base.join("data"));assert_eq!(initial.paths.cache_dir,base.join("cache"));assert!(!base.exists());
        fs::create_dir_all(base.join("install")).unwrap();let local=base.join("install/vodka.exe");fs::write(&local,b"fixture").unwrap();
        assert_eq!(Config::initial(&base).paths.larp_exe,local);
    });
}

#[test]
#[cfg(windows)]
fn legacy_core_is_not_migrated_and_safe_paths_allow_settings_repairs() {
    isolated_rebirth(|_, _| {}, |root| {
        let file = root.join("launcher-config.json");
        let old = root.join("old");
        fs::create_dir(&old).unwrap();
        let stamp = format!("MZ\0VODKA-BUILD-ID:{};", env!("VODKA_BUILD_ID"));
        fs::write(old.join("vodka.exe"), &stamp).unwrap();
        fs::write(root.join("vodka.exe"), &stamp).unwrap();
        let mut paths = Paths {
            larp_exe: old.join("LARP.EXE"),
            ..Paths::default()
        };
        let original = paths.clone();
        assert!(!config::migrate_core_exe(&mut paths, Some(root)));
        assert_eq!(paths, original);
        paths.larp_exe = old.join("missing.exe");
        let original = paths.clone();
        assert!(!config::migrate_core_exe(&mut paths, Some(root)));
        assert_eq!(paths, original);
        assert_eq!(fs::read(old.join("vodka.exe")).unwrap(), stamp.as_bytes());
        assert_eq!(fs::read(root.join("vodka.exe")).unwrap(), stamp.as_bytes());
        let invalid = json!({"paths":{"larpExe":old.join("vodka.exe"), "dataDir":root.join("data"), "cacheDir":root.join("cache")}}).to_string();
        fs::write(&file, &invalid).unwrap();
        assert!(Config::load(root).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), invalid);
        for (workers, clamped) in [(0, 0), (1, 5), (5, 5), (6, 6), (7, 7), (8, 8), (99, 8)] {
            fs::write(
                &file,
                json!({
                    "language": "unsupported", "paths": {"dataDir":root.join("data"),"cacheDir":root.join("cache")},
                    "launch": {"subrenderWorkers": workers, "rt": "off", "gameLanguage": "unknown",
                               "dsPreferNative": true, "console": "series-x"}
                })
                .to_string(),
            )
            .unwrap();
            let loaded = Config::load(root).unwrap();
            assert!(loaded.paths.larp_exe.as_os_str().is_empty());
            assert_eq!(loaded.language, "auto");
            assert_eq!(loaded.launch.game_language, "auto");
            assert_eq!(loaded.launch.rt, "hardware");
            assert_eq!(loaded.launch.console, "series-x");
            assert_eq!(loaded.launch.ds_input, config::PlayStationInput::Native);
            assert_eq!(loaded.launch.subrender_workers, clamped);
            loaded.validate().unwrap();
            let saved: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
            assert_eq!(saved, to_value(loaded).unwrap());
        }
    });
}

#[test]
fn launcher_palettes_and_legacy_colors_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = Config::initial(dir.path());
    for preset in [
        "ember", "obsidian", "paper", "vice", "ocean", "leonida", "zinc", "chalk",
    ] {
        config.theme.preset = preset.into();
        config.save(dir.path()).unwrap();
        assert_eq!(Config::load(dir.path()).unwrap().theme, config.theme);
    }

    // Ink was saved as Obsidian with explicit token overrides.
    config.theme = serde_json::from_value(json!({
        "preset": "obsidian",
        "colors": {
            "bg": "#000000", "bg-elevated": "#080808", "surface": "#111111",
            "surface-hover": "#1d1d1d", "border": "#2c2c2c", "border-strong": "#686868",
            "fg": "#ffffff", "fg-muted": "#c2c2c2", "fg-subtle": "#808080",
            "accent": "#ffffff", "accent-fg": "#000000", "ok": "#ffffff",
            "warn": "#b8b8b8", "danger": "#ffffff"
        }
    }))
    .unwrap();
    config.save(dir.path()).unwrap();
    assert_eq!(Config::load(dir.path()).unwrap().theme, config.theme);
    config.theme.preset = "unknown".into();
    assert!(config.validate().is_err());
}

#[test]
fn retired_mission_choices_never_hide_saved_preferences() {
    let temp = tempfile::tempdir().unwrap();
    for choice in ["catering", "scriptRead", "unknown"] {
        let mut saved = to_value(Config::initial(temp.path())).unwrap();
        saved["missionGuard"] = json!(choice);
        saved["language"] = json!("de");
        saved["launch"]["steadierSound"] = json!(true);
        fs::write(temp.path().join("launcher-config.json"), saved.to_string()).unwrap();
        let config = Config::read_saved(temp.path()).unwrap().unwrap();
        assert_eq!(config.language, "de");
        assert!(config.launch.steadier_sound);
        assert!(serde_json::to_value(config).unwrap().get("missionGuard").is_none());
    }
}

#[test]
fn unknown_json_survives_a_clean_read_but_is_dropped_on_rewrite() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let file = root.join("launcher-config.json");
    let mut input = to_value(Config::initial(root)).unwrap();
    input["rainFixDefaultV090"] = json!(true);
    input["future"] = json!({"value": 1});
    input["launch"]["future"] = json!(2);
    input["paths"]["future"] = json!(3);
    input["theme"]["future"] = json!(4);
    let original = input.to_string();
    fs::write(&file, &original).unwrap();
    let config = Config::load(root).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
    // Both ordinary saves and migrations rewrite only fields known to Config.
    config.save(root).unwrap();
    let saved = fs::read(&file).unwrap();
    let json: Value = serde_json::from_slice(&saved).unwrap();
    for object in [&json, &json["launch"], &json["paths"], &json["theme"]] {
        assert!(object.get("future").is_none());
    }
    input["launch"]["rt"] = json!("off");
    fs::write(&file, input.to_string()).unwrap();
    assert_eq!(Config::load(root).unwrap(), config);
    assert_eq!(fs::read(&file).unwrap(), saved);
}

#[test]
fn malformed_json_bootstraps_with_a_notice_without_rewriting_the_file() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("launcher-config.json");
    fs::write(&file, "{").unwrap();
    let bootstrap = load_bootstrap(&Launcher::new(temp.path().to_owned())).unwrap();
    assert_eq!(bootstrap.config_path, file);
    assert!(bootstrap.notice.unwrap().contains("launcher-config.json"));
    assert_eq!(fs::read(&file).unwrap(), b"{");
}

#[test]
#[cfg(windows)]
fn path_picker_contract_validates_type_extension_and_writable_ancestors() {
    isolated_rebirth(|_, _| {}, |root| {
        let install = root.join("install");
        fs::create_dir_all(&install).unwrap();
        fs::write(install.join("vodka.exe"), "").unwrap();
        fs::create_dir(install.join("mods")).unwrap();
        fs::create_dir(install.join("shader-replace")).unwrap();
        for name in [GAME_EXE, "custom.EXE", "larp-launcher.exe", "vodka-launcher.exe", "file.INI", "file.DLL"] {
            fs::write(root.join(name), "").unwrap();
        }
        // Absent state paths can be selected without creating them.
        for (key, path) in [("dataDir", root.join("data")), ("cacheDir", root.join("cache"))] {
            assert!(check_path(key.into(), path.clone()).is_ok(), "{key}");
            assert!(!path.exists());
        }
        fs::create_dir(root.join("data")).unwrap();
        fs::write(root.join("data/bindings.ini"), "").unwrap();
        for (key, optional, valid, invalid) in [
            ("gameDir", false, root.to_owned(), root.join("missing")),
            ("larpExe", false, install.join("vodka.exe"), root.join("custom.EXE")),
            ("cacheDir", false, root.join("cache"), root.join("file.INI")),
            ("dataDir", false, root.join("data"), root.join("file.DLL/child")),
            ("bindings", true, root.join("data/bindings.ini"), root.join("file.INI")),
            ("modsDir", true, install.join("mods"), root.to_owned()),
            ("shaderReplace", true, install.join("shader-replace"), root.to_owned()),
        ] {
            assert_eq!(check_path(key.into(), PathBuf::new()).is_ok(), optional, "{key}");
            assert!(check_path(key.into(), "relative".into()).is_err(), "{key}");
            assert!(check_path(key.into(), valid).is_ok(), "{key}");
            assert!(check_path(key.into(), invalid).is_err(), "{key}");
        }
        assert!(check_path("mfgUnlocker".into(), PathBuf::new()).is_ok());
        assert!(check_path("mfgUnlocker".into(), root.join("file.DLL")).is_err());
        for name in ["larp-launcher.exe", "vodka-launcher.exe", "file.INI", "missing.exe", GAME_EXE] {
            assert!(validate_path("larpExe", &root.join(name)).is_err());
        }
        assert!(validate_path("unknown", root).is_err());
        fs::write(root.join("7952987A"), "").unwrap();
        assert!(validate_path("dataDir", root).is_err());
        fs::write(root.join(".larp-root"), "").unwrap();
        for key in ["cacheDir", "dataDir"] {
            assert!(validate_path(key, &root.join("new")).is_err());
        }
        // Positive layout is accepted by both picker and save. External objects
        // and even a local but unreviewed MFG DLL must fail at both boundaries.
        let mut valid = Config::initial(root);
        valid.paths.bindings = root.join("data/bindings.ini");
        valid.paths.mods_dir = install.join("mods");
        valid.paths.shader_replace = install.join("shader-replace");
        valid.save(root).unwrap();
        for (key, path) in [("bindings", root.join("file.INI")), ("modsDir", root.to_owned()), ("shaderReplace", root.to_owned()), ("mfgUnlocker", root.join("file.DLL"))] {
            let mut invalid = valid.clone();
            match key {
                "bindings" => invalid.paths.bindings = path.clone(),
                "modsDir" => invalid.paths.mods_dir = path.clone(),
                "shaderReplace" => invalid.paths.shader_replace = path.clone(),
                _ => invalid.launch.mfg_unlocker = path.clone(),
            }
            assert!(invalid.save(root).is_err(), "{key}");
            assert!(check_path(key.into(), path).is_err(), "{key}");
            assert_eq!(Config::load(root).unwrap(), valid);
        }
    });
}

#[test]
fn update_progress_payload() {
    for total in [None, Some(8_000_000_000_u64)] {
        let progress = updater::UpdateProgress {
            stage: "download".into(),
            message: "Downloading".into(),
            bytes: 5_000_000_000,
            total,
        };
        assert_eq!(
            to_value(progress).unwrap(),
            json!({
                "stage": "download", "message": "Downloading", "bytes": 5_000_000_000_u64, "total": total
            })
        );
    }
}

#[test]
fn rebirth_experimental_install_ipc_is_explicit_by_id_without_path_or_url() {
    let dispatch=include_str!("main.rs");
    assert!(dispatch.lines().any(|line|line.trim()=="install_experimental_runtime,"));
    for id in runtimes::EXPERIMENTAL_IDS {
        assert_eq!(foundation::request("install_experimental_runtime",&json!({
            "runtimeId":id,"licenseAccepted":true,"riskAccepted":true
        })).is_ok(),cfg!(windows),"{id}");
    }
    for payload in [
        json!({}),json!({"runtimeId":"mfg","licenseAccepted":true}),
        json!({"runtimeId":"mfg","licenseAccepted":true,"riskAccepted":false}),
        json!({"runtimeId":"agility","licenseAccepted":true,"riskAccepted":true}),
        json!({"runtimeId":"../mfg","licenseAccepted":true,"riskAccepted":true}),
        json!({"runtimeId":"mfg","licenseAccepted":true,"riskAccepted":true,"url":"https://example.invalid"}),
        json!({"runtimeId":"mfg","licenseAccepted":true,"riskAccepted":true,"sourceDir":"C:/untrusted"}),
        json!({"runtimeId":"mfg","licenseAccepted":true,"riskAccepted":true,"automatic":true}),
    ]{assert!(foundation::request("install_experimental_runtime",&payload).is_err(),"{payload}");}
}
#[test]
fn nv_profile_ipc_has_no_path_and_requires_exact_review_token_and_risk() {
    let dispatch=include_str!("main.rs");
    for name in ["nv_profile_preview","nv_profile_apply"] {
        assert!(dispatch.lines().any(|line|line.trim()==format!("{name},")));
    }
    assert_eq!(foundation::request("nv_profile_preview",&json!({})).is_ok(),cfg!(windows));
    assert!(foundation::request("nv_profile_preview",&json!({"path":"C:/other/vodka.exe"})).is_err());
    let token="a".repeat(64);
    assert_eq!(foundation::request("nv_profile_apply",&json!({"token":token,"acceptedRisk":true})).is_ok(),cfg!(windows));
    for payload in [
        json!({"token":token}),json!({"token":token,"acceptedRisk":false}),
        json!({"token":"short","acceptedRisk":true}),
        json!({"token":token,"acceptedRisk":true,"path":"C:/other/vodka.exe"}),
        json!({"token":token,"acceptedRisk":true,"elevated":true}),
        json!({"token":token,"acceptedRisk":true,"automatic":true}),
    ]{assert!(foundation::request("nv_profile_apply",&payload).is_err(),"{payload}");}
}
#[test]
fn reviewed_virage_import_requires_native_picker_and_never_enables_legacy_start() {
    let dispatch = include_str!("main.rs").split("tauri::generate_handler![").nth(1).unwrap().split("];" ).next().unwrap();
    assert!(dispatch.lines().any(|line| line.trim() == "import_benchmark_package,"));
    assert!(!dispatch.lines().any(|line| line.trim() == "start_benchmark,"));
    assert_eq!(foundation::request("import_benchmark_package", &json!({})).is_ok(), cfg!(windows));
    for payload in [json!({"archive":"C:/example.zip"}),json!({"url":"https://example.invalid/a.zip"}),json!({"automatic":true}),json!({"sha256":"x"})] {
        assert!(foundation::request("import_benchmark_package", &payload).is_err());
    }
    assert!(foundation::request("start_benchmark", &json!({})).is_err());
}
