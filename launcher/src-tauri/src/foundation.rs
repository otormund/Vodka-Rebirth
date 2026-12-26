//! A stale WebView is not permission to provision runtimes or cross profiles.
use crate::{Reply, rebirth, reply};
use anyhow::{Result, ensure};
use std::path::Path;
pub fn request(command: &str, payload: &serde_json::Value) -> Reply<()> {
    if command=="select_state_root" {
        return reply((||{
            ensure!(cfg!(windows)&&payload.as_object().is_some_and(|m|m.len()==4)
                && matches!(payload.get("kind").and_then(|v|v.as_str()),Some("data"|"cache"))
                && payload.get("path").and_then(|v|v.as_str()).is_some_and(|p|Path::new(p).is_absolute())
                && payload.get("expectedPath").and_then(|v|v.as_str()).is_some()
                && payload.get("confirmed").and_then(|v|v.as_bool())==Some(true),
                "Confirm the exact Rebirth state folder selection");
            Ok(())
        })());
    }
    if command == "import_benchmark_package" {
        return reply((|| {
            ensure!(cfg!(windows) && payload.as_object().is_some_and(|map| map.is_empty()),
                "VIrage import uses the explicit local ZIP picker only");
            Ok(())
        })());
    }
    if command=="nv_profile_preview" {
        return reply((|| {
            ensure!(cfg!(windows)&&payload.as_object().is_some_and(|map|map.is_empty()),
                "NVIDIA profile preview takes no arguments on Windows");
            Ok(())
        })());
    }
    if command=="nv_profile_apply" {
        return reply((|| {
            ensure!(cfg!(windows)&&payload.as_object().is_some_and(|map|map.len()==2)
                &&payload.get("acceptedRisk").and_then(|v|v.as_bool())==Some(true)
                &&payload.get("token").and_then(|v|v.as_str()).is_some_and(|s|crate::rebirth_native_mod_policy::lower_hex(s,64)),
                "Confirm the exact NVIDIA profile preview and acknowledge its shared profile risk");
            Ok(())
        })());
    }
    if matches!(
        command,
        "begin_runtime_batch"
            | "install_runtimes"
            | "import_runtime"
            | "install_compiler_ipc"
            | "check_mod_update"
            | "link_mod"
            | "check_mods_dir"
            | "start_benchmark"
            | "import_saves"
            | "check_save_folder"
            | "import_launcher_settings"
            | "pc_fix"
            | "pc_setup_preview"
            | "pc_setup_apply"
    ) {
        return Err("This legacy operation is not supported by Vodka Rebirth; nothing was changed.".into());
    }
    if matches!(command, "list_mods" | "list_mod_profiles") {
        return reply((|| {
            ensure!(payload.as_object().is_some_and(|map| map.is_empty()), "Local mods requests take no folder or configuration arguments");
            Ok(())
        })());
    }
    if command == "open_mods_folder" {
        return reply((|| {
            ensure!(payload.as_object().is_some_and(|map| map.is_empty() || map.len() == 1
                && map.get("kind").and_then(|v| v.as_str()).is_some_and(|kind| kind == "default" || cfg!(windows) && matches!(kind, "plugins" | "scripts"))),
                "Only local Rebirth mod folders may be opened");
            Ok(())
        })());
    }
    if command == "toggle_vise" {
        return reply((|| {
            ensure!(cfg!(windows) && payload.as_object().is_some_and(|map| map.len() == 1)
                && payload.get("enabled").and_then(|value| value.as_bool()).is_some(), "Invalid local VISE selection");
            Ok(())
        })());
    }
    if command == "toggle_vise_item" {
        return reply((|| {
            ensure!(cfg!(windows) && payload.as_object().is_some_and(|map| map.len() == 3)
                && payload.get("enabled").and_then(|value| value.as_bool()).is_some(), "Invalid local VISE item selection");
            let kind = payload.get("kind").and_then(|value| value.as_str()).unwrap_or_default();
            let name = payload.get("name").and_then(|value| value.as_str()).unwrap_or_default();
            ensure!(crate::mods::valid_vise_item(kind, name), "Invalid local VISE item name or kind");
            Ok(())
        })());
    }
    if matches!(command, "native_mod_status" | "preview_native_mods" | "revoke_native_mods") {
        return reply((|| {
            ensure!(cfg!(windows) && payload.as_object().is_some_and(|map| map.is_empty()), "Native mod permission requests take no arguments on Windows");
            Ok(())
        })());
    }
    if command == "confirm_native_mods" {
        return reply((|| {
            use crate::rebirth_native_mod_policy::{build_id_valid, lower_hex};
            ensure!(cfg!(windows) && payload.as_object().is_some_and(|map| map.len() == 3)
                && payload.get("acceptedRisk").and_then(|value| value.as_bool()) == Some(true)
                && payload.get("buildId").and_then(|value| value.as_str()).is_some_and(build_id_valid)
                && payload.get("inventoryDigest").and_then(|value| value.as_str()).is_some_and(|digest| lower_hex(digest,64)),
                "Review the exact mod inventory and accept the native-code risk before enabling mods");
            Ok(())
        })());
    }
    if command == "toggle_mod" {
        return reply((|| {
            ensure!(payload.as_object().is_some_and(|map| map.len() == 2)
                && payload.get("enabled").and_then(|value| value.as_bool()).is_some(), "Invalid local mod selection");
            let path = payload.get("path").and_then(|value| value.as_str()).map(Path::new)
                .ok_or_else(|| anyhow::anyhow!("Missing local mod file"))?;
            let folder = rebirth::root()?.join("install/mods");
            ensure!(path.parent() == Some(folder.as_path()), "Only the local Rebirth mods folder is allowed");
            rebirth::check(path)?;
            Ok(())
        })());
    }
    if command == "edit_mod_profile" {
        return reply((|| {
            ensure!(payload.as_object().is_some_and(|map| map.len() == 2)
                && payload.get("active").and_then(|value| value.as_str()).is_some(), "Invalid local mod profile request");
            let action = payload.get("action").and_then(|value| value.as_object()).ok_or_else(|| anyhow::anyhow!("Invalid mod profile action"))?;
            let kind = action.get("kind").and_then(|value| value.as_str());
            ensure!(match kind {
                Some("create" | "select" | "rename") => action.len() == 2 && action.get("name").and_then(|value| value.as_str()).is_some(),
                Some("delete" | "restore") => action.len() == 1,
                _ => false,
            }, "Invalid mod profile action");
            Ok(())
        })());
    }
    if matches!(command, "find_saves" | "preview_save_import" | "import_save_slots") {
        return reply(crate::save_import::copy_only::request(command, payload));
    }
    // Exact, read-only signed-release metadata requests. They have no
    // caller-selected URL, tag, runtime, path or provisioning parameters.
    // The command itself checks the compiled-in trust pin before networking.
    if matches!(command, "check_update" | "previous_releases") {
        return reply((|| {
            ensure!(cfg!(windows), "Rebirth release metadata checks are available on Windows only");
            ensure!(payload.as_object().is_some_and(|map| map.is_empty()), "Update metadata requests take no arguments");
            Ok(())
        })());
    }
    // A click confirms an exact authenticated forward release; never a path or URL.
    if command == "install_update" {
        return reply((|| {
            ensure!(cfg!(windows), "Signed Rebirth updates are available on Windows only");
            ensure!(payload.as_object().is_some_and(|map| map.len() == 2), "Expected only the release tag and manifest digest");
            let tag = payload.get("tag").and_then(|v| v.as_str()).ok_or_else(|| anyhow::anyhow!("Missing release tag"))?;
            let digest = payload.get("manifestSha256").and_then(|v| v.as_str()).ok_or_else(|| anyhow::anyhow!("Missing release manifest SHA-256"))?;
            crate::updater::validate_forward_request(tag, digest)
        })());
    }
    // Unlike the inherited catalog, this route accepts neither a package ID,
    // URL, automatic/batch flag nor an imported path. Consent is per request.
    if command == "install_dlss_sr" {
        return reply((|| {
            ensure!(cfg!(windows), "DLSS download is available on Windows only");
            ensure!(
                payload.as_object().is_some_and(|map| map.len() == 2)
                    && payload.get("licenseAccepted").and_then(|v| v.as_bool()) == Some(true),
                "Accept the NVIDIA DLSS SDK license before downloading"
            );
            let exe = payload.get("larpExe").and_then(|v| v.as_str()).filter(|s| !s.is_empty());
            ensure!(
                exe.is_some() && rebirth::runner(&rebirth::root()?)?.as_deref() == exe.map(Path::new),
                "Only the local Rebirth install is allowed"
            );
            Ok(())
        })());
    }
    // Manual, individual vendor packages only; no arbitrary archive or URL IPC.
    if command == "install_official_runtime" {
        #[cfg(windows)]
        return reply((|| {
            ensure!(
                payload.as_object().is_some_and(|map| map.len() == 3)
                    && payload.get("licenseAccepted").and_then(|v| v.as_bool()) == Some(true),
                "Accept the selected official runtime license before downloading"
            );
            let id = payload.get("runtimeId").and_then(|v| v.as_str()).unwrap_or("");
            ensure!(crate::runtimes::rebirth_official::allowed_id(id), "Unsupported official runtime");
            let exe = payload.get("larpExe").and_then(|v| v.as_str()).filter(|s| !s.is_empty());
            ensure!(
                exe.is_some() && rebirth::runner(&rebirth::root()?)?.as_deref() == exe.map(Path::new),
                "Only the local Rebirth install is allowed"
            );
            Ok(())
        })());
        #[cfg(not(windows))]
        return Err("Official runtime downloads are available on Windows only".into());
    }
    if command == "open_link" && matches!(payload.get("name").and_then(|v| v.as_str()),
        Some("dlss-license" | "agility-license" | "sdl-license" | "fsr-license" | "xess-license"
            | "streamline-license" | "streamline-release" | "streamline-notices")) {
        return reply((|| {
            ensure!(payload.as_object().is_some_and(|map| map.len() == 1), "Official license links take no URL override");
            Ok(())
        })());
    }
    if command == "experimental_runtime_status" {
        return reply((|| {
            ensure!(cfg!(windows) && payload.as_object().is_some_and(|m| m.is_empty()),
                "Experimental status takes no arguments and is Windows only");
            Ok(())
        })());
    }
    if matches!(command,"experimental_activation_status"|"revoke_experimental_activation") {
        return reply((|| {
            ensure!(cfg!(windows) && payload.as_object().is_some_and(|map|map.is_empty()), "Experimental permission requests take no arguments on Windows");
            Ok(())
        })());
    }
    if command == "preview_experimental_activation" {
        return reply((|| {
            use crate::rebirth_experimental_policy::Lane;
            ensure!(cfg!(windows) && payload.as_object().is_some_and(|map|map.len()==1)
                && payload.get("runtimeId").and_then(|v|v.as_str()).and_then(Lane::parse).is_some(),
                "Choose a supported catalog experimental activation lane");
            Ok(())
        })());
    }
    if command == "confirm_experimental_activation" {
        return reply((|| {
            use crate::rebirth_experimental_policy::Lane;
            let lane=payload.get("runtimeId").and_then(|v|v.as_str()).and_then(Lane::parse)
                .ok_or_else(||anyhow::anyhow!("Unsupported experimental activation lane"))?;
            ensure!(cfg!(windows) && payload.as_object().is_some_and(|map| map.len() == 5)
                && payload.get("buildId").and_then(|v|v.as_str()).is_some_and(crate::rebirth_native_mod_policy::build_id_valid)
                && payload.get("sha256").and_then(|v|v.as_str())==Some(lane.sha256())
                && payload.get("licenseAccepted").and_then(|v|v.as_bool())==Some(true)
                && payload.get("riskAccepted").and_then(|v|v.as_bool())==Some(true),
                "Review the exact catalog component and build, and accept the compatibility risk and license terms");
            Ok(())
        })());
    }
    if matches!(command, "download_experimental_runtime" | "install_experimental_runtime") {
        return reply((|| {
            ensure!(cfg!(windows), "Experimental downloads and installs are available on Windows only");
            ensure!(payload.as_object().is_some_and(|map| map.len() == 3)
                && payload.get("licenseAccepted").and_then(|v|v.as_bool()) == Some(true)
                && payload.get("riskAccepted").and_then(|v|v.as_bool()) == Some(true),
                "Explicit license and experimental risk acceptance are required");
            let id = payload.get("runtimeId").and_then(|v|v.as_str()).unwrap_or("");
            ensure!(crate::runtimes::experimental_id(id), "Choose a known experimental component");
            Ok(())
        })());
    }
    if command == "import_experimental_runtime" {
        return reply((|| {
            ensure!(cfg!(windows), "Experimental imports are available on Windows only");
            ensure!(payload.as_object().is_some_and(|map| map.len() == 4)
                && payload.get("licenseAccepted").and_then(|v|v.as_bool()) == Some(true)
                && payload.get("riskAccepted").and_then(|v|v.as_bool()) == Some(true),
                "Explicit license and experimental risk acceptance are required");
            let id = payload.get("runtimeId").and_then(|v|v.as_str()).unwrap_or("");
            let source = payload.get("sourceDir").and_then(|v|v.as_str()).unwrap_or("");
            ensure!(crate::runtimes::experimental_id(id) && Path::new(source).is_absolute(),
                "Choose a known experimental component and a local source folder");
            Ok(())
        })());
    }
    if command == "open_link" && matches!(payload.get("name").and_then(|v| v.as_str()),
        Some("nr-release" | "nr-license" | "open-nr-license" | "int8-notices" | "mfg-notice" | "frame-warp-info")) {
        return reply((|| {
            ensure!(payload.as_object().is_some_and(|map| map.len() == 1), "Experimental information links take no URL override");
            Ok(())
        })());
    }
    if matches!(command, "create_desktop_shortcut" | "remove_desktop_shortcut") {
        return reply((|| {
            ensure!(cfg!(windows), "Rebirth desktop shortcuts are available on Windows only");
            ensure!(payload.as_object().is_some_and(|map| map.is_empty()), "Desktop shortcut requests take no arguments");
            Ok(())
        })());
    }
    if command == "open_link" && matches!(payload.get("name").and_then(|v| v.as_str()), Some("releases" | "report-issue")) {
        return reply((|| {
            ensure!(payload.as_object().is_some_and(|map| map.len() == 1), "Rebirth links take no URL or report override");
            Ok(())
        })());
    }
    if command == "open_link"
        && !matches!(
            payload.get("name").and_then(|v| v.as_str()),
            Some("sdk-license" | "nvidia-driver" | "website" | "fluxer" | "dlss-license")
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
                        "bindingsPath" | "bindings" => {
                            let parent=p.parent().ok_or_else(||anyhow::anyhow!("Missing bindings data root"))?;
                            let data=rebirth::state_path(base,"data",Some(parent))?;
                            ensure!(p==data.join("bindings.ini"),"Bindings must use a registered Rebirth data directory");
                            if let Some(selected)=map.get("dataDir").and_then(|v|v.as_str()){
                                ensure!(Path::new(selected)==data,"Bindings differ from the selected data directory");
                            }
                            rebirth::check(p)?;
                        }
                        "modsDir" | "shaderReplace" => {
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
#[cfg(all(test, windows))]
#[test]
fn vise_ipc_only_accepts_explicit_local_selections() {
    use serde_json::json;
    assert!(request("toggle_vise", &json!({"enabled": true})).is_ok());
    assert!(request("toggle_vise", &json!({"enabled": false, "config": {}})).is_err());
    assert!(request("toggle_vise", &json!({"enabled": "true"})).is_err());
    assert!(request("toggle_vise_item", &json!({"kind":"plugin", "name":"Example.asi", "enabled":false})).is_ok());
    assert!(request("toggle_vise_item", &json!({"kind":"script", "name":"Example.luau", "enabled":true})).is_ok());
    for (kind, name) in [("plugins", "Example.asi"), ("plugin", "../Example.asi"), ("plugin", "file.luau"), ("script", "C:\\Example.luau"), ("script", "NUL.luau")] {
        assert!(request("toggle_vise_item", &json!({"kind":kind, "name":name, "enabled":true})).is_err());
    }
    assert!(request("toggle_vise_item", &json!({"kind":"script", "name":"Example.luau", "enabled":true, "path":"elsewhere"})).is_err());
    for payload in [json!({}), json!({"kind":"default"}), json!({"kind":"plugins"}), json!({"kind":"scripts"})] {
        assert!(request("open_mods_folder", &payload).is_ok());
    }
    for payload in [json!({"kind":"extra"}), json!({"kind":"../outside"}), json!({"kind":"scripts", "path":"elsewhere"}), json!({"kind":null})] {
        assert!(request("open_mods_folder", &payload).is_err());
    }
}
