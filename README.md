# Vodka Rebirth

Vodka Rebirth is an independent continuation of **VODKA 0.9.2**, focused on advancing the port's rendering technology, performance, graphical fidelity and stability on Windows. The project aims to scale across different hardware configurations, from memory-constrained systems to high-end GPUs. It is not just a low-spec optimization fork.

[Install on Windows](#install-on-windows) · [Installation troubleshooting](#installation-troubleshooting)

## Vision

Our development priorities are:

- **Performance and scalability:** reduce CPU/GPU overhead, stalls and inconsistent frame times without sacrificing rendering correctness.
- **Graphics and modern rendering:** improve image quality, texture detail and level-of-detail (LOD) behavior, and investigate modern upscaling and frame-generation techniques where hardware and runtime support permit.
- **Shaders and pipelines:** improve translation, compilation, caching and resource reuse while preserving compatible cached data.
- **Streaming and memory:** make asset loading and VRAM/RAM management more efficient, including under demanding scenes and fast movement.
- **Stability and compatibility:** investigate crashes, rendering regressions and hardware-specific behavior without silently changing user settings, game files or saves.
- **Engineering and measurement:** use reproducible builds, regression tests and controlled visual/performance comparisons, distinguishing native rendered frame rates from generated frames.

These are development goals, not a list of features guaranteed to work in the current build. Direct3D 12 is the current rendering API.

## v0.0.1 compatibility

Check [Releases](https://github.com/otormund/Vodka-Rebirth/releases) for availability and the [changelog](CHANGELOG.md) for features and known limitations. This early version still needs broader hardware and gameplay testing.

VODKA documented Windows 10/11 x64, an x86-64-v3 CPU with AVX2, and a Direct3D 12 GPU (NVIDIA RTX or AMD RDNA 2 and newer) with at least 8 GB of VRAM. These are **upstream requirements**, not a Rebirth compatibility guarantee. GPUs with 6 GB of VRAM are a profiling target, not a supported minimum.

## Install on Windows

### First installation

1. Open [Vodka Rebirth Releases](https://github.com/otormund/Vodka-Rebirth/releases). Choose a published stable release and expand **Assets**. If no stable release is listed, the installer cannot complete a new installation.
2. Download **`Vodka-Rebirth-Installer.zip`** and choose **Extract All** in Windows. Open the extracted folder. If the installer ZIP is unavailable, download the three files below individually from the same release. Keep all three together with their original names.

   | File | Purpose |
   | --- | --- |
   | `vodka-rebirth-bootstrap.exe` | Installer to run |
   | `rebirth-bootstrap.json` | Identifies the release and expected installer |
   | `rebirth-bootstrap.sig` | Signature for the installer manifest |

3. Run `vodka-rebirth-bootstrap.exe` from the extracted folder. Confirm installation of the bootstrap for your Windows account. When prompted, confirm the version to download from GitHub. Internet access is required.
4. Wait for the launcher to open, then follow [First launch](#first-launch). Keep your existing game installation separate. Rebirth does not include game files.

### How signatures and updates work

The maintainer signs two manifests. The bootstrap checks the installer manifest and executable, then downloads `rebirth-update.json`, `rebirth-update.sig` and `vodka-rebirth-win64.zip` for the exact release. It verifies the update manifest and package before installing the launcher, core and replacement shaders together. The installation receipt lets Rebirth recognize that installation on later launches.

**You do not need a signing key or password.** Extracting the ZIP manually skips creation of the installation receipt. GitHub's **Source code** archives are for developers.

When the launcher offers an update, close the game and choose **Update** to approve it. Keep the existing installation and receipt together. Do not manually replace individual executables.

### Installation troubleshooting

| Message or symptom | What to do |
| --- | --- |
| Missing bootstrap files or signature mismatch | Stop and download the three bootstrap files again from the same official release. Check for renamed files and mixed versions. |
| `GitHub release metadata returned HTTP 404 Not Found` | Check that the exact tag, such as `v0.0.1`, has a publicly accessible release. A tag alone or a draft is insufficient. If the release was withdrawn, download all three files from an available stable release. |
| `Rebirth install is occupied without a signed receipt` | Close the game and launcher. Open `%LOCALAPPDATA%\app.otormund.vodkarebirth` in File Explorer. If `install` belongs to an old test or manual installation, rename only that folder to an unused backup name such as `install-backup`. Keep `data`, `cache`, `updates` and any custom folders intact. Retry the bootstrap. Keep the backup until you have checked your files and settings. If you previously installed a signed release, preserve the installation and seek support before moving anything. |

### First launch

1. Select your own legitimate compatible game installation in the launcher. Game assets are not supplied.
2. Open **System > Runtimes** and use **Install** or **Repair** on individual components as needed. Official and experimental runtimes are separate; each transfer is manually confirmed after reviewing the source and license. Experimental packages can also be imported from an explicitly selected local folder. No runtime is downloaded automatically.
3. Use **Verify all runtimes** to recheck the installed files. **Verified** means the installed files match the pinned catalog, not that a graphics feature is active, supported by the GPU, safe to execute or proven to work in gameplay. **Checking...** is a verification in progress, not a successful result. Installation alone does not change graphics settings.
4. Select supported graphics settings; optional experimental activation is a separate choice (see below). Prepare shaders as needed and then use **Play**. Initial shader preparation can take time; compatible caches are retained, but new builds can require some recompilation.
5. Use the local save import flow if migrating a save. It copies the chosen source without overwriting the original. Review a crash report before sharing it; **Copy report** uses the native Windows clipboard.

### Experimental runtime choices

These are implemented compatibility paths, not hardware certifications:

| Component | Intended eligibility and activation |
| --- | --- |
| NVIDIA Reflex 2 Frame Warp | GeForce RTX 20/30/40/50, with a recognized driver and a supported SDK path; Frame Generation must be off. Select Enable after installation and review the settings. |
| NVIDIA-signed DLSS 5 Neural Rendering | GeForce RTX 50, NVIDIA driver 610.88 or newer; Frame Generation must be off. |
| Community openNR | Unsigned model for GeForce RTX 20/30/40, NVIDIA driver 610.88 or newer; Frame Generation must be off, and NVIDIA does not support this community path. |
| DLSS INT8 Accelerator | Community acceleration option for GeForce RTX 20/30. Select the original DLSS INT8 acceleration option; the optional FG hook is only requested for compatible DLSS Frame Generation. |
| Universal MFG-Unlocker | Community frame-generation option for GeForce RTX 20/30 (2x/3x/4x) or RTX 40 (3x/4x); native RTX 40 2x does not require it. Select the original Unlock frame generation option and compatible DLSS FG settings. |

Frame Warp and Neural Rendering use explicit activation consent in the experimental component's actions menu, bound to a compatible paired build and exact runtime. INT8 and MFG retain their explicit original launch options and cannot hook together. Runtime and actual adapter checks still apply at Play; selection is not proof of success. Community DLLs execute native code with the user's privileges and are not NVIDIA-certified; pinned hashes identify the reviewed bytes but do not guarantee their safety.

### Local mods and VISE

Native mod execution is a separate opt-in and is disabled by default. The **Mods** tab manages the locally installed VISE proxy, plugin and script selections, local folders and ordinary native DLL/ASI mods, including ViceHook. The local package remains user-installed; third-party mod files are not bundled or automatically downloaded. File selection does not authorize execution: review the exact local inventory and current paired build using the Native mods control before Play. Review is required again if the approved selection changes. Shader preparation does not load the selected mods or VISE proxy.

If the permission status is temporarily unavailable during an operation, wait until the launcher is idle and use **Refresh**. The updated source distinguishes a failed status read from a genuinely unsupported build, discards stale permission snapshots during refresh and makes at most one deferred idle retry. This improves diagnosis; it does not authorize mods automatically. In-game plugin/script behavior remains to be validated.

### Built-in Ultrawide and PC Setup

The latest source restores the built-in VI-Ultrawide library by outcome, not an external DLL download. The Ultrawide option in the display settings uses the local `ultrawide/uw-options.ini` beside the Rebirth core when Resolution is Auto; an explicit resolution wins and does not silently change the saved toggle. The public path is in-memory only during Play, does not overwrite an existing options file, and does not restore or change the game's executable. Shader preparation does not activate Ultrawide.

PC Setup's Health scan remains read-only. The restored advisory actions are manual: Apply recommended graphics settings, open NVIDIA's driver download page, and switch to the authenticated bundled shader pack when appropriate without deleting the previous folder.

The source also restores **Apply NV Profile** as a separate, explicitly reviewed NVIDIA shader-heap profile operation. The preview shows the paired core, existing or planned application association, profile and before/after value, including the risk that other applications or VODKA forks share the profile. After explicit confirmation the launcher verifies the paired build and current profile again, applies only the original shader-heap bit if needed, and checks the result using a fresh driver session. Nothing is applied automatically on Play, at startup or by the Health scan. The launcher does not request elevation itself; if the driver requires administrator rights, it advises reopening the launcher as administrator to review and retry, then reopening normally before Play.

These source-level changes have automated fixture coverage, but the latest integrated compilation and real-use checks remain pending. No live NVIDIA driver-profile write has been tested as part of this restoration. Other system-wide setup changes are not claimed as validated here.

### Dedicated data and shader-cache folders

The current development source restores individual **Saves and settings** and **Shader cache** folder selection in the launcher. Browse to or enter a dedicated new/empty folder on an eligible fixed local drive, or select a folder previously registered for this Rebirth installation, then confirm the change. Rebirth checks the folder's role and ownership before using it; overlapping, redirected, old-port, game, system and install locations are not adopted. The signed launcher/core/shader installation stays separate.

Switching folders does not move, copy, merge or delete any existing settings, saves or caches. A newly selected data folder starts fresh and a new cache folder may need shader preparation. The former folders remain intact and can be selected again; each folder can also be reset to its Rebirth default. Key bindings follow the selected data folder. Copy-only save import remains a separate action. The folder-selection source and regression fixtures are ready for consolidated-build and real-path testing; this is not a claim that the previously installed QA candidate contains this feature.

### Benchmark package preparation

The development source includes a manual import path for the exact reviewed **VIrage 1.0.0 Windows x64** local ZIP. The archive, manifest and expected member hashes are verified before staging the package in Rebirth's local benchmark tools area. Verification of the reviewed ZIP matched all 77 manifest-listed files, as well as the pinned manifest itself. This checks package identity, not successful installation on another PC or runtime functionality.

There is no automatic download, legacy-host fetch or execution at import. A verified package does not enable a benchmark run. The **Start benchmark** control remains unavailable until the dedicated isolated controller and VIrage 1.0.0 report-format validation are completed. Benchmarking and in-game results are therefore not yet release-validated.

## Building from source (Windows x64)

The core, launcher and internal playtest runner are separate build targets. You do **not** need the game, a game save, a shader translation cache or a previous VODKA installation to compile the source and run the offline checks.

### 1. Prerequisites

Install or provide reviewed local versions of:

- Windows x64, PowerShell and Git.
- Rust **1.98.1**, with the `x86_64-pc-windows-msvc` toolchain specified in [rust-toolchain.toml](rust-toolchain.toml).
- Visual Studio C++ Build Tools (MSVC x64) and the Windows SDK. The recorded build environment uses MSVC **14.44.35207** and Windows SDK **10.0.26100.0**; the launcher build checks these versions.
- The DirectX Shader Compiler, **DXC** (`dxc.exe`), for the replacement shaders. The core build searches the Windows Kits, then PATH; if needed, set `DXC` to the absolute path of your reviewed compiler executable.
- For the launcher only: Node.js **26.5.0**, local pnpm **11.21.0**, an approved pnpm store v11, and the Evergreen WebView2 Runtime to display the launcher when launched.

Allow ample free disk space. The optimized Rust build uses fat LTO and can take significant time and storage. The clean launcher recipe requires at least 32 GiB free; internal playtest staging has a separate 20 GiB free-space reserve. Do not free space by deleting your game, saves or existing shader caches.

### 2. Get the source and prepare locked dependencies

Clone Rebirth's own repository and work from its root (or use your existing verified Git checkout):

~~~powershell
git clone https://github.com/otormund/Vodka-Rebirth.git
Set-Location Vodka-Rebirth
git rev-parse --short HEAD
~~~

Use the reviewed branch or commit you intend to build. A full Git checkout is required by the launcher verification recipe. There are no Git submodules in the current tree; tracked third-party source files and replacement shader sources are already included. Do not substitute missing game files or runtime DLLs for source dependencies.

The build commands below intentionally use **locked, offline** Cargo dependencies. If your Cargo cache is empty, review the lockfiles and obtain the required archives as a separate, explicitly authorized network step before going offline. For example, a first-time locked Cargo fetch can populate the cache without compiling:

~~~powershell
# Optional dependency acquisition, only after reviewing the lockfiles and allowing network access.
cargo fetch --locked --target x86_64-pc-windows-msvc
# Also needed if you plan to build the separate launcher workspace:
cargo fetch --locked --target x86_64-pc-windows-msvc --manifest-path launcher/src-tauri/Cargo.toml
~~~

For the launcher, also provide the approved local `launcher/.pnpm-store` (store v11) corresponding to its pinned [pnpm lockfile](launcher/pnpm-lock.yaml), using the reviewed pinned pnpm CLI with dependency lifecycle scripts disabled. The launcher recipe does not bootstrap npm, silently fetch missing packages or install tools; its check reports missing or mismatched inputs.

### 3. Compile the native core

In a Windows developer PowerShell with the pinned toolchain available, run from the repository root:

~~~powershell
$env:CARGO_NET_OFFLINE = 'true'
$env:RUSTUP_AUTO_INSTALL = '0'
$env:CARGO_INCREMENTAL = '0'
$env:VODKA_BUILD_ID = 'dev'

cargo build --locked --offline --release -j 3 -p larp --bin vodka
~~~

The executable is `target/release/vodka.exe`. Here `--release` selects the optimized Cargo profile; it does not create or publish a Rebirth release. For a debug build, omit `--release` (output: `target/debug/vodka.exe`).

The signed public release uses a separate author-only core recipe. The reviewed author checkout must be clean, at the neutral path `C:\RebirthRelease\Vodka-Rebirth` on the Windows system drive, and contain the configured public signing key. The author supplies the exact reviewed full commit and the same paired build ID as the launcher. The read-only preflight is:

~~~powershell
$reviewedCommit = (git rev-parse HEAD).Trim()
$pairedBuildId = 'REPLACE_WITH_REVIEWED_PAIRED_BUILD_ID'
node tools/rebirth/core-build.mjs preflight --reviewed-commit $reviewedCommit --build-id $pairedBuildId
node --test tools/rebirth/core-build.test.mjs
~~~

The preflight neither compiles a release nor issues a release receipt. The actual author release build requires separate authorization, fresh isolated output, at least 32 GiB free, reviewed signing trust and a fresh exact replacement shader inventory with per-file and aggregate hashes independently checked by the packager before signing. A development executable or an old shader pack is not a substitute for that verification.

The core build script automatically compiles tracked HLSL replacements under `shaders/replace/` with DXC, writes the generated pack to `target/shader-replace/` and stages it for the appropriate executable layout. Pay attention to shader compilation failures: a copied pack from another version is not a substitute for the outputs of your source build. This is **not** precompilation of the game's entire shader cache.

You can record and inspect your own known build without opening the game:

~~~powershell
Get-FileHash -Algorithm SHA256 .\target\release\vodka.exe
.\target\release\vodka.exe --version
powershell.exe -NoProfile -File .\tools\rebirth\core-smoke.ps1 -Action Plan
~~~

See the [developer checks](docs/development/testing.md) for regression tests. A dev-stamped executable is for inspection and cannot substitute for an authenticated public release pair.

### 4. Compile the launcher (optional)

The Tauri launcher has a separate Cargo workspace and TypeScript/Vite frontend. First supply the approved pinned pnpm CLI script:

~~~powershell
$env:REBIRTH_PNPM_JS = Read-Host 'Absolute path to the reviewed pnpm 11.21.0 CLI .cjs or .mjs file'

node --test tools/rebirth/build.test.mjs
node tools/rebirth/build.mjs check
node tools/rebirth/build.mjs debug
~~~

The verification recipe checks the pinned tools, registry archives and frontend inputs. It builds fresh frontend assets from the local pnpm store with a frozen lock and lifecycle scripts disabled, then compiles the native launcher. Debug output: `launcher/src-tauri/target/debug/vodka-rebirth-launcher.exe`.

For an author-approved, optimized public launcher build, use a clean reviewed commit, the configured signing public key and the same build ID as the native core. The ID combines the first 12 lowercase hexadecimal commit characters, a hyphen and a 14-digit UTC timestamp:

~~~powershell
$BuildId = (git rev-parse --short=12 HEAD) + '-' + (Get-Date -AsUTC -Format yyyyMMddHHmmss)
node tools/rebirth/build.mjs release --build-id $BuildId
~~~

Output: `launcher/src-tauri/target/release/vodka-rebirth-launcher.exe`. Build receipts are saved under `launcher/src-tauri/target/rebirth-evidence/`. Add --clean for an isolated fresh native target. Compiling alone does not produce an installer or signed installation receipt, enable public gameplay, or publish a release.

### 5. Internal playtest build (separate and optional)

The explicitly gated internal runner is not the normal core or a public playable build. To compile it separately from the same reviewed source:

~~~powershell
$env:VODKA_BUILD_ID = 'rebirth-internal'
cargo build --locked --offline --release -j 3 -p larp --features rebirth-playtest --bin vodka-playtest

powershell.exe -NoProfile -File .\tools\rebirth\playtest.ps1 -Action Plan
~~~

Output: `target/release/vodka-playtest.exe`. Plan is an inspection step, not a game launch.

Actual internal testing requires additional approved local inputs: the exact verified runner and matching replacement shader pack, the pinned D3D12 Agility runtime and license, the wrapper's verified vendor runtime sidecars and private cache seed, a fresh isolated Rebirth profile, and your own legitimate compatible game installation. Those runtime prerequisites and game assets are not supplied by the source build. If an input is unavailable or a hash does not match, stop rather than bypassing verification, downloading arbitrary DLLs, or using the old updater.

Review the Plan, StageOnly and Verify actions of the playtest wrapper before any separate explicit local-risk test. The internal runner uses a private test profile, disables ordinary mod loading and stages no optional mods. A normal Windows process is not a security sandbox; GPU vendor runtimes may use their own system caches or networking. Do not run it against a primary game save or overwrite another port's installation.

For help, [search existing issues](https://github.com/otormund/Vodka-Rebirth/issues) or [report a problem](https://github.com/otormund/Vodka-Rebirth/issues/new/choose).

## Development and contribution

- [Contributing](CONTRIBUTING.md): reproducible issues, patches, tests and attribution. See [AGENTS.md](AGENTS.md) for repository engineering guidelines.

Game assets and proprietary game binaries are **not included**. The repository is not a distributor of the game. Any in-game test requires your own legitimate compatible copy; keep game files, personal saves, caches, private logs and dumps out of the repository.

## License and credits

Vodka Rebirth builds on **VODKA by skuza and its contributors**. It is an independent fork and is not affiliated with the original developers or the game publisher. The project is licensed under [GPL-3.0-or-later](LICENSE); third-party code retains its own licenses and notices. See [CREDITS.md](CREDITS.md) for full upstream credits.

The [original VODKA 0.9.2 README](docs/upstream/README-0.9.2.md) is preserved as historical documentation, not as a supported Rebirth download, installation or update guide.
