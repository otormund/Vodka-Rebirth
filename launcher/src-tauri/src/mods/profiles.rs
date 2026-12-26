//! The active profile lives in the actual loader folders and native launch flag.
//! Based on @Skila's https://git.vodka.build/skuza/vodka/pulls/48.
//! Keep inactive selections outside the config that older launchers rewrite.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Profiles {
    active: String,
    saved: BTreeMap<String, Selection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending: Option<Recovery>,
    // The active profile can still own choices for an unselected runner or extra folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    detached: Option<Selection>,
}

impl Default for Profiles {
    fn default() -> Self {
        Self {
            active: "Default".into(),
            saved: BTreeMap::new(),
            pending: None,
            detached: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Selection {
    native_off: bool,
    // A folder is a namespace. A newly installed mod belongs to the active
    // profile only. Unknown folders (e.g. a new runner) keep their own state.
    folders: BTreeMap<PathBuf, BTreeSet<String>>,
    vise: BTreeMap<PathBuf, bool>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", content = "name", rename_all = "snake_case")]
pub(crate) enum Action {
    Create(String),
    Select(String),
    Rename(String),
    Delete,
    Restore,
}

type Moves = Vec<(PathBuf, PathBuf)>;
const FILE: &str = "mod-profiles.json";
const LIMIT: u64 = 8 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Recovery {
    outgoing: Selection,
    destinations: BTreeSet<PathBuf>,
}

// Only names and recovery status cross IPC. Paths never enter shareable profiles.
#[derive(Serialize)]
pub(crate) struct Summary {
    pub(super) active: String,
    saved: Vec<String>,
    pub(super) pending: bool,
}

pub(crate) fn summary(base: &Path) -> Result<Summary> {
    let profiles = load(base)?;
    Ok(Summary {
        active: profiles.active,
        saved: profiles.saved.into_keys().collect(),
        pending: profiles.pending.is_some(),
    })
}

fn load(base: &Path) -> Result<Profiles> {
    let Some(bytes) = read_optional(&base.join(FILE), LIMIT)? else {
        return Ok(Profiles::default());
    };
    let profiles: Profiles = serde_json::from_slice(&bytes)?;
    let mut names = HashSet::new();
    for name in profiles.saved.keys().chain([&profiles.active]) {
        crate::profiles::valid_name(name)?;
        ensure!(
            name.trim() == name && names.insert(name.to_lowercase()),
            "profile-name"
        );
    }
    ensure!(
        profiles.active == "Default" || profiles.saved.contains_key("Default"),
        "profile-missing"
    );
    Ok(profiles)
}

fn store(base: &Path, profiles: &Profiles) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(profiles)?;
    ensure!(bytes.len() as u64 <= LIMIT, "Could not save the profile.");
    crate::settings::atomic_write(&base.join(FILE), &bytes)
}

// Only build paths from the live, validated scan. Saved paths are lookup keys
// and never authorize a file operation.
// None means a fresh profile with every switch off.
fn plan(config: &Config, target: Option<&Selection>) -> Result<(Selection, Moves)> {
    plan_mode(config, target, None)
}

fn plan_mode(config: &Config, target: Option<&Selection>, local_base: Option<&Path>) -> Result<(Selection, Moves)> {
    let list = if let Some(base) = local_base { local::list(base) } else { list(config) };
    ensure!(list.warnings.is_empty(), "{}", list.warnings.join("\n"));
    let mut current = Selection {
        native_off: local_base.is_some() || config.launch.disable_native_mods,
        folders: BTreeMap::new(),
        vise: BTreeMap::new(),
    };
    let mut moves = Vec::new();
    if let Some(vise) = &list.vise {
        let enabled = match target {
            None => false,
            Some(saved) => saved.vise.get(&vise.dir).copied().unwrap_or(vise.enabled),
        };
        if enabled != vise.enabled {
            moves.push((
                proxy(&vise.dir)?,
                vise.dir.join(if enabled { PROXY } else { PROXY_OFF }),
            ));
        }
        current.vise.insert(vise.dir.clone(), vise.enabled);
    }
    let mut folder = |dir: &Path, entries: &[ViseItem], native: bool| -> Result<()> {
        let empty = BTreeSet::new();
        let saved = match target {
            None => Some(&empty),
            Some(profile) => profile.folders.get(dir),
        };
        let active = current.folders.entry(dir.to_owned()).or_default();
        for entry in entries {
            ensure!(!entry.conflict, "File conflict: {}", entry.path.display());
            let key = entry.name.to_lowercase();
            if entry.enabled {
                active.insert(key.clone());
            }
            let Some(saved) = saved else { continue };
            let enable = saved.contains(&key);
            if enable == entry.enabled {
                continue;
            }
            let dest = if enable {
                dir.join(&entry.name)
            } else if native {
                dir.join(format!("{}.disabled", entry.name))
            } else {
                dir.join(".disabled").join(&entry.name)
            };
            moves.push((entry.path.clone(), dest));
        }
        Ok(())
    };
    for dir in list.folders {
        let entries = if local_base.is_some() { local::scan_local(&dir.path)? } else { scan(&dir.path, None)? };
        folder(&dir.path, &entries, true)?;
    }
    if let Some(vise) = list.vise {
        folder(&vise.plugins_dir, &vise.plugins, false)?;
        folder(&vise.scripts_dir, &vise.scripts, false)?;
    }
    Ok((current, moves))
}

#[derive(Debug)]
struct RollbackFailed(String);

impl std::fmt::Display for RollbackFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Rollback failed: {}", self.0)
    }
}

impl std::error::Error for RollbackFailed {}

fn apply(moves: &Moves, save: impl FnOnce() -> Result<()>) -> Result<()> {
    let mut applied = 0;
    let result = (|| {
        for (from, to) in moves {
            if let Some(parent) = to.parent().filter(|p| p.ends_with(".disabled")) {
                create_dir(parent)?;
            }
            move_file(from, to)?;
            applied += 1;
        }
        save()
    })();
    if let Err(error) = result {
        let mut failures = Vec::new();
        for (from, to) in moves[..applied].iter().rev() {
            if let Err(e) = move_file(to, from) {
                failures.push(format!("{e:#}"));
            }
        }
        if !failures.is_empty() {
            return Err(error.context(RollbackFailed(failures.join("; "))));
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn edit(base: &Path, config: Config, action: Action) -> Result<Config> {
    let active = summary(base)?.active;
    edit_checked(base, config, action, &active)
}

pub(crate) fn edit_checked(
    base: &Path,
    config: Config,
    action: Action,
    active: &str,
) -> Result<Config> {
    edit_mode(base, config, action, active, false)
}

pub(crate) fn edit_local_checked(base: &Path, config: Config, action: Action, active: &str) -> Result<Config> {
    edit_mode(base, config, action, active, true)
}

fn edit_mode(base: &Path, mut config: Config, action: Action, active: &str, local_only: bool) -> Result<Config> {
    let mut previous = load(base)?;
    let local_base = local_only.then_some(base);
    let _local_guard = if local_only { local::pin_dir(base)? } else { None };
    if local_only {
        let dir = local::dir(base)?;
        let check = |selection: &Selection| -> Result<()> {
            ensure!(selection.vise.is_empty() && selection.folders.keys().all(|path| path == &dir),
                "Legacy or external mod profile paths are not managed by Rebirth");
            Ok(())
        };
        for selection in previous.saved.values().chain(previous.detached.iter()) { check(selection)?; }
        if let Some(recovery) = &previous.pending {
            check(&recovery.outgoing)?;
            ensure!(recovery.destinations.iter().all(|path| path.parent() == Some(dir.as_path())),
                "External mod profile recovery is disabled");
        }
        config.launch.disable_native_mods = true;
    }
    ensure!(previous.active == active, "profile-missing");
    let plan = |config: &Config, target: Option<&Selection>| -> Result<(Selection, Moves)> {
        let planned = plan_mode(config, target, local_base)?;
        ensure!(!local_only || _local_guard.is_some() || planned.1.is_empty(), "The mods folder appeared during profile planning. Refresh and try again.");
        Ok(planned)
    };
    let before = config.launch.disable_native_mods;
    if let Some(recovery) = previous.pending.take() {
        ensure!(matches!(action, Action::Restore), "profile-recovery");
        // A journal can only narrow a fresh plan. Never rename a path from disk
        // directly, or touch new files installed since the interrupted switch.
        let (live, mut changes) = plan(&config, Some(&recovery.outgoing))?;
        // New folders have no recorded moves. If an original folder is missing,
        // keep the journal and tell the player what to reconnect before retrying.
        for dir in recovery.outgoing.vise.keys() {
            ensure!(
                live.vise.contains_key(dir),
                "Restore the original VISE installation in {} and try again.",
                dir.display()
            );
        }
        for dir in recovery.outgoing.folders.keys() {
            ensure!(
                live.folders.contains_key(dir),
                "Restore the original mod folder selection for {} and try again.",
                dir.display()
            );
        }
        changes.retain(|(from, _)| recovery.destinations.contains(from));
        config.launch.disable_native_mods = local_only || recovery.outgoing.native_off;
        // Leave the journal in place on any failure, including another interruption.
        apply(&changes, || {
            config.save(base)?;
            if let Err(error) = store(base, &previous) {
                config.launch.disable_native_mods = before;
                config.save(base)?;
                return Err(error);
            }
            Ok(())
        })?;
        return Ok(config);
    }
    ensure!(!matches!(action, Action::Restore), "profile-missing");
    let mut profiles = previous.clone();
    let outgoing;
    let moves;
    let incoming;
    let deleting = matches!(action, Action::Delete);
    let creating = matches!(action, Action::Create(_));
    match action {
        Action::Create(name) | Action::Rename(name) => {
            let name = name.trim();
            crate::profiles::valid_name(name)?;
            ensure!(creating || profiles.active != "Default", "profile-name");
            let key = name.to_lowercase();
            ensure!(
                key != "default"
                    && (!creating || profiles.active.to_lowercase() != key)
                    && !profiles.saved.keys().any(|n| n.to_lowercase() == key),
                "profile-duplicate"
            );
            if !creating {
                profiles.active = name.to_owned();
                store(base, &profiles)?;
                return Ok(config);
            }
            (outgoing, moves) = plan(&config, None)?;
            config.launch.disable_native_mods = true;
            incoming = None;
            profiles.active = name.to_owned();
        }
        action => {
            let name = match action {
                Action::Select(name) => name,
                _ => "Default".to_owned(),
            };
            let target = profiles.saved.remove(&name).context("profile-missing")?;
            (outgoing, moves) = plan(&config, Some(&target))?;
            profiles.active = name;
            config.launch.disable_native_mods = local_only || target.native_off;
            incoming = Some(target);
        }
    }
    if !deleting {
        let mut saved = outgoing.clone();
        if let Some(detached) = profiles.detached.take() {
            for (dir, files) in detached.folders {
                saved.folders.entry(dir).or_insert(files);
            }
            for (dir, enabled) in detached.vise {
                saved.vise.entry(dir).or_insert(enabled);
            }
        }
        profiles.saved.insert(previous.active.clone(), saved);
    }
    profiles.detached = incoming.and_then(|mut selected| {
        selected
            .folders
            .retain(|dir, _| !outgoing.folders.contains_key(dir));
        selected
            .vise
            .retain(|dir, _| !outgoing.vise.contains_key(dir));
        (!selected.folders.is_empty() || !selected.vise.is_empty()).then_some(selected)
    });
    // Atomically record the old state before the first rename. The final
    // replacement commits the switch and removes the journal in one write.
    previous.pending = Some(Recovery {
        outgoing,
        destinations: moves.iter().map(|(_, to)| to.clone()).collect(),
    });
    store(base, &previous)?;
    let mut config_changed = false;
    let result = apply(&moves, || {
        config.save(base)?;
        config_changed = true;
        store(base, &profiles)
    });
    if let Err(error) = result {
        if config_changed {
            config.launch.disable_native_mods = before;
            config.save(base)?;
        }
        if !error.is::<RollbackFailed>() {
            previous.pending = None;
            store(base, &previous)?;
        }
        return Err(error);
    }
    Ok(config)
}

#[test]
fn failed_move_or_config_write_rolls_back_in_reverse_order() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let moves = vec![
        (dir.join("one.asi.off"), dir.join("one.asi")),
        (dir.join("two.dll"), dir.join("two.dll.disabled")),
    ];
    for (from, _) in &moves {
        fs::write(from, b"live")?;
    }
    fs::write(&moves[1].1, b"other")?;
    assert!(apply(&moves, || panic!("unexpected save")).is_err());
    assert_eq!(fs::read(&moves[1].1)?, b"other");
    fs::remove_file(&moves[1].1)?;
    assert!(apply(&moves, || bail!("disk full")).is_err());
    for (from, to) in moves {
        assert_eq!(fs::read(from)?, b"live");
        assert!(!to.exists());
    }
    Ok(())
}

#[test]
fn interrupted_switch_requires_explicit_recovery_after_first_or_last_move() -> Result<()> {
    for count in [1, 2] {
        let temp = tempfile::tempdir()?;
        let base = temp.path();
        let mut config = Config::initial(base);
        config.launch.disable_native_mods = false; // historical fixture, not the Rebirth default
        let install = base.join("install");
        let dir = install.join("mods");
        fs::create_dir_all(&dir)?;
        config.paths.larp_exe = install.join("vodka.exe");
        fs::write(&config.paths.larp_exe, b"fixture")?;
        for file in ["one.dll", "two.asi"] {
            fs::write(dir.join(file), b"live")?;
        }
        let (outgoing, moves) = plan(&config, None)?;
        assert_eq!(moves.len(), 2);
        store(
            base,
            &Profiles {
                pending: Some(Recovery {
                    outgoing,
                    destinations: moves.iter().map(|(_, to)| to.clone()).collect(),
                }),
                ..Default::default()
            },
        )?;
        for (from, to) in moves.iter().take(count) {
            move_file(from, to)?;
        }
        config.launch.disable_native_mods = true;
        config.save(base)?;
        fs::write(dir.join("new.dll"), b"later")?;
        assert!(edit(base, config.clone(), Action::Create("New".into())).is_err());
        assert!(summary(base)?.pending);

        let runner = base.join("runner");
        let other = runner.join("mods");
        fs::create_dir_all(&other)?;
        fs::write(other.join("one.dll"), b"other")?;
        let mut changed = config.clone();
        changed.paths.mods_dir = other.clone();
        let journal = fs::read(base.join(FILE))?;
        let error = edit(base, changed, Action::Restore).unwrap_err();
        assert!(error.to_string().contains("External mod directories"));
        assert_eq!(fs::read(base.join(FILE))?, journal);

        let restored = edit(base, config, Action::Restore)?;
        assert_eq!(fs::read(other.join("one.dll"))?, b"other");
        assert!(!restored.launch.disable_native_mods);
        assert!(!summary(base)?.pending);
        for (from, _) in moves {
            assert_eq!(fs::read(from)?, b"live");
        }
        assert_eq!(fs::read(dir.join("new.dll"))?, b"later");
    }
    Ok(())
}

#[test]
fn local_only_profiles_never_restore_legacy_execution_or_vise_selection() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = temp.path();
    let dir = base.join("install/mods");
    fs::create_dir_all(&dir)?;
    let mut config = Config::initial(base);
    config.paths.larp_exe = base.join("install/vodka.exe");
    fs::write(&config.paths.larp_exe, b"fixture")?;
    let one = dir.join("one.asi");
    let proxy = base.join("install/xinput1_4.dll");
    fs::write(&one, b"local")?;
    fs::write(&proxy, b"legacy proxy left alone")?;
    config.launch.disable_native_mods = false;
    let config = edit_local_checked(base, config, Action::Create("Work".into()), "Default")?;
    assert!(config.launch.disable_native_mods && one.with_extension("asi.disabled").is_file());
    let config = edit_local_checked(base, config, Action::Select("Default".into()), "Work")?;
    assert!(config.launch.disable_native_mods && one.is_file());
    assert_eq!(fs::read(proxy)?, b"legacy proxy left alone");
    let mut saved = load(base)?;
    saved.saved.get_mut("Work").unwrap().vise.insert(base.join("old"), true);
    store(base, &saved)?;
    let before = fs::read(base.join(FILE))?;
    assert!(edit_local_checked(base, config, Action::Select("Work".into()), "Default").is_err());
    assert_eq!(fs::read(base.join(FILE))?, before);
    assert!(one.is_file());
    Ok(())
}

#[test]
fn failed_reverse_move_preserves_both_files() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let from = temp.path().join("one.dll");
    let to = from.with_extension("dll.disabled");
    fs::write(&from, b"live")?;
    let error = apply(&vec![(from.clone(), to.clone())], || {
        fs::write(&from, b"other")?;
        bail!("failed save")
    })
    .unwrap_err();
    assert!(error.is::<RollbackFailed>());
    assert_eq!(fs::read(from)?, b"other");
    assert_eq!(fs::read(to)?, b"live");
    Ok(())
}

#[test]
fn invalid_sidecar_is_never_reset_by_an_edit() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join(FILE);
    for data in [
        r#"{"active":"Lost","saved":{}}"#,
        r#"{"active":"Default","saved":{"default":{"native_off":true,"folders":{},"vise":{}}}}"#,
        "{",
    ] {
        fs::write(&path, data)?;
        assert!(edit(temp.path(), Config::default(), Action::Create("New".into())).is_err());
        assert_eq!(fs::read_to_string(&path)?, data);
    }
    Ok(())
}

#[test]
fn external_folders_never_change_selections_or_unknown_files() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = temp.path();
    let mut config = Config::initial(base);
    for name in ["first", "second"] {
        let dir = base.join(name);
        fs::create_dir(&dir)?;
        let file = dir.join("same.dll");
        fs::write(&file, b"original")?;
        config.paths.mods_dir = dir;
        let err = edit(base, config.clone(), Action::Create("Other".into())).unwrap_err();
        assert!(err.to_string().contains("External mod directories"));
        assert_eq!(fs::read(file)?, b"original");
        assert!(!base.join(FILE).exists());
        assert!(!base.join("launcher-config.json").exists());
    }
    Ok(())
}

#[test]
fn failed_config_save_preserves_previous_sidecar_and_files() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = temp.path();
    let mut config = Config::initial(base);
    let mods = base.join("install/mods");
    fs::create_dir_all(&mods)?;
    config.paths.larp_exe = base.join("install/vodka.exe");
    fs::write(&config.paths.larp_exe, b"fixture")?;
    let path = mods.join("one.asi");
    fs::write(&path, b"live")?;
    store(base, &Profiles::default())?;
    let before = fs::read(base.join(FILE))?;
    fs::create_dir(base.join("launcher-config.json"))?;
    assert!(edit(base, config, Action::Create("Other".into())).is_err());
    assert_eq!(before, fs::read(base.join(FILE))?);
    assert_eq!(fs::read(path)?, b"live");
    Ok(())
}
