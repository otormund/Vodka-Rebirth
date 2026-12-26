use std::{env, fs, path::PathBuf};

include!("../../crates/larp-gpu/src/retired_shaders.rs");

const PACK_EXTENSIONS: &[&str] = &["dxil", "views", "interface", "cbvs", "srvs", "tsrvs", "tuavs"];

fn emit_shipped_shaders() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let shaders_dir = manifest_dir.join("../../shaders/replace");
    println!("cargo:rerun-if-changed=../../crates/larp-gpu/src/retired_shaders.rs");
    println!("cargo:rerun-if-changed={}", shaders_dir.display());

    let mut names: Vec<String> = Vec::new();
    if let Ok(entries) = fs::read_dir(&shaders_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
                continue;
            };
            let shipped = match ext.to_ascii_lowercase().as_str() {
                "hlsl" => path.with_extension("dxil"),
                ext if ext != "dxil" && PACK_EXTENSIONS.contains(&ext) => path,
                _ => continue,
            };
            if let Some(name) = shipped.file_name().and_then(|n| n.to_str()) {
                names.push(name.to_ascii_lowercase());
            }
        }
    }
    // Retired sources may already be gone. Recognize their old files for
    // cleanup without requiring them in the current release pack.
    for stem in RETIRED {
        for ext in PACK_EXTENSIONS {
            names.push(format!("{stem}.{ext}"));
        }
    }
    names.sort();
    names.dedup();

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let mut code = format!("pub(crate) const PACK_EXTENSIONS: &[&str] = &{PACK_EXTENSIONS:?};\n");
    code.push_str("pub(crate) const SHIPPED_SHADERS: &[&str] = &[\n");
    for name in &names {
        code.push_str(&format!("    {name:?},\n"));
    }
    code.push_str("];\n");
    code.push_str("pub(crate) const RELEASE_SHADERS: &[&str] = &[\n");
    for name in &names {
        if let Some((stem, _)) = name.rsplit_once('.') && !RETIRED.contains(&stem) {
            code.push_str(&format!("    {name:?},\n"));
        }
    }
    code.push_str("];\n");
    fs::write(out_dir.join("shipped_shaders.rs"), code).unwrap();
}

/// Loads every static import from System32 (`LOAD_LIBRARY_SEARCH_SYSTEM32`),
/// never from the launcher's folder, where game mods may have left their own
/// `winmm.dll` or `dxgi.dll`. Windows applies it before `main`, which limits
/// later loads itself (see src/platform/windows/dll_search.rs).
fn limit_imports_to_system32() {
    let target = |key: &str| env::var(key).unwrap_or_default();
    if target("CARGO_CFG_TARGET_OS") == "windows" && target("CARGO_CFG_TARGET_ENV") == "msvc" {
        println!("cargo:rustc-link-arg-bin=vodka-rebirth-launcher=/DEPENDENTLOADFLAG:0x800");
    }
}

fn main() {
    println!("cargo:rerun-if-changed=icons/icon.ico");
    println!("cargo:rerun-if-changed=icons/icon.png");
    // Release identity checked by scripts/build-release.ps1 (see apps/larp/build.rs).
    println!("cargo:rerun-if-env-changed=VODKA_BUILD_ID");
    let id = env::var("VODKA_BUILD_ID").ok().filter(|v| !v.is_empty());
    println!("cargo:rustc-env=VODKA_BUILD_ID={}", id.as_deref().unwrap_or("dev"));
    println!("cargo:rerun-if-env-changed=VODKA_SOURCE_COMMIT");
    let commit = env::var("VODKA_SOURCE_COMMIT").unwrap_or_else(|_| "dev".into());
    println!("cargo:rustc-env=VODKA_SOURCE_COMMIT={commit}");
    // Local developer QA is a distinct explicit Debug feature; ordinary
    // Release builds cannot carry a private core pin or QA build marker.
    for name in ["VODKA_LOCAL_QA_ID","VODKA_LOCAL_QA_CORE_SHA256","VODKA_LOCAL_QA_SOURCE_STATE"] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    if env::var_os("CARGO_FEATURE_REBIRTH_LOCAL_QA").is_some() {
        assert_eq!(env::var("PROFILE").as_deref(),Ok("debug"),"Local QA launcher must use the Debug profile");
        assert!(id.as_deref().unwrap_or("dev")=="dev","Local QA cannot carry a public release build ID");
        assert!(include_str!("src/updater/update-public-key.hex").trim().is_empty(),"Local QA must not use the production update key");
        let qa_id=env::var("VODKA_LOCAL_QA_ID").expect("Explicit local QA ID required");
        let (commit,time)=qa_id.strip_prefix("qa-").and_then(|s|s.split_once('-')).expect("Invalid local QA ID");
        assert!(commit.len()==12&&commit.bytes().all(|c|c.is_ascii_digit()||(b'a'..=b'f').contains(&c))
            &&time.len()==14&&time.bytes().all(|c|c.is_ascii_digit()),"Invalid local QA ID");
        for name in ["VODKA_LOCAL_QA_CORE_SHA256","VODKA_LOCAL_QA_SOURCE_STATE"] {
            let value=env::var(name).expect("Explicit reviewed local QA build digest required");
            assert!(value.len()==64&&value.bytes().all(|c|c.is_ascii_digit()||(b'a'..=b'f').contains(&c)),
                "Invalid local QA build digest");
            println!("cargo:rustc-env={name}={value}");
        }
        println!("cargo:rustc-env=VODKA_LOCAL_QA_ID={qa_id}");
    }
    emit_shipped_shaders();
    limit_imports_to_system32();
    tauri_build::build();
}
