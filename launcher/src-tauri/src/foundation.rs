//! A stale WebView is not permission to provision runtimes or cross profiles.
use crate::{Reply, rebirth, reply};
use anyhow::{Result, ensure};
use std::path::Path;
pub fn request(command: &str, payload: &serde_json::Value) -> Reply<()> {
    if matches!(
        command,
        "check_update"
            | "previous_releases"
            | "install_update"
            | "begin_runtime_batch"
            | "install_runtimes"
            | "import_runtime"
            | "install_compiler_ipc"
            | "check_mod_update"
            | "start_benchmark"
            | "import_saves"
            | "import_save_slots"
            | "import_launcher_settings"
    ) {
        return Err("Unavailable in the offline Vodka Rebirth foundation; nothing was downloaded or imported.".into());
    }
    if command == "open_link"
        && !matches!(
            payload.get("name").and_then(|v| v.as_str()),
            Some("sdk-license" | "nvidia-driver")
        )
    {
        return Err("Upstream project links are not Rebirth release channels.".into());
    }
    if command == "start_process" && payload.get("kind").and_then(|v| v.as_str()) == Some("profile")
    {
        return Err("System profile changes are disabled in this build.".into());
    }
    fn visit(base: &Path, value: &serde_json::Value) -> Result<()> {
        if let Some(map) = value.as_object() {
            for (key, value) in map {
                if let Some(s) = value.as_str() {
                    if s.is_empty() {
                        ensure!(
                            !matches!(key.as_str(), "dataDir" | "cacheDir"),
                            "An empty state path is not allowed"
                        );
                        continue;
                    }
                    let p = Path::new(s);
                    match key.as_str() {
                        "dataDir" => {
                            rebirth::state_path(base, "data", Some(p))?;
                        }
                        "cacheDir" => {
                            rebirth::state_path(base, "cache", Some(p))?;
                        }
                        "larpExe" => {
                            ensure!(
                                rebirth::runner(base)?.as_deref() == Some(p),
                                "Only the local Rebirth install is allowed"
                            );
                        }
                        "bindingsPath" | "bindings" | "modsDir" | "shaderReplace" => {
                            let slot = match key.as_str() {
                                "modsDir" => "install/mods",
                                "shaderReplace" => "install/shader-replace",
                                _ => "data/bindings.ini",
                            };
                            ensure!(
                                p == base.join(slot),
                                "External paths are disabled in the Rebirth foundation"
                            );
                            rebirth::check(p)?;
                        }
                        _ => (),
                    }
                }
            }
        }
        Ok(())
    }
    reply((|| {
        let base = rebirth::root()?;
        visit(&base, payload)?;
        if let Some(p) = payload.get("config").and_then(|c| c.get("paths")) {
            visit(&base, p)?;
        }
        Ok(())
    })())
}
