# Vodka Rebirth

Vodka Rebirth is an independent continuation of **VODKA 0.9.2**, focused on advancing the port's rendering technology, performance, graphical fidelity and stability on Windows. The project aims to scale across different hardware configurations, from memory-constrained systems to high-end GPUs. It is not just a low-spec optimization fork.

## Vision

Our development priorities are:

- **Performance and scalability:** reduce CPU/GPU overhead, stalls and inconsistent frame times without sacrificing rendering correctness.
- **Graphics and modern rendering:** improve image quality, texture detail and level-of-detail (LOD) behavior, and investigate modern upscaling and frame-generation techniques where hardware and runtime support permit.
- **Shaders and pipelines:** improve translation, compilation, caching and resource reuse while preserving compatible cached data.
- **Streaming and memory:** make asset loading and VRAM/RAM management more efficient, including under demanding scenes and fast movement.
- **Stability and compatibility:** investigate crashes, rendering regressions and hardware-specific behavior without silently changing user settings, game files or saves.
- **Engineering and measurement:** use reproducible builds, regression tests and controlled visual/performance comparisons, distinguishing native rendered frame rates from generated frames.

These are development goals, not a list of features guaranteed to work in the current build. Direct3D 12 is the current rendering API.

## v0.0.1 development status

**This is development source, not a general-purpose playable release.** Rebirth has its own versioning, application identity, local build tools and an isolated internal playtest path. The normal core and launcher still gate game execution and shader preparation; there is no supported public installer or automatic update channel.

The foundation includes offline build and inspection contracts, local launcher and native-core builds, regression testing and controlled internal playtest tooling. A successful compilation or synthetic test does not establish gameplay compatibility, a particular FPS gain or a lower VRAM requirement. Hardware and visual validation are separate release criteria. See the [changelog](CHANGELOG.md) for the changes planned for v0.0.1.

VODKA documented Windows 10/11 x64, an x86-64-v3 CPU with AVX2, and a Direct3D 12 GPU (NVIDIA RTX or AMD RDNA 2 and newer) with at least 8 GB of VRAM. These are **upstream requirements**, not a Rebirth compatibility guarantee. GPUs with 6 GB of VRAM are a profiling target, not a supported minimum.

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

For the launcher, also provide the approved local `launcher/.pnpm-store` (store v11) corresponding to its pinned [pnpm lockfile](launcher/pnpm-lock.yaml), using the reviewed pinned pnpm CLI with dependency lifecycle scripts disabled. The launcher recipe does not bootstrap npm, silently fetch missing packages or install tools; its check reports missing or mismatched inputs. The pinned bundle hash, supported versions and checks are defined in the [launcher build recipe](tools/rebirth/build.mjs).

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

The core build script automatically compiles tracked HLSL replacements under `shaders/replace/` with DXC, writes the generated pack to `target/shader-replace/` and stages it for the appropriate executable layout. Pay attention to shader compilation failures: a copied pack from another version is not a substitute for the outputs of your source build. This is **not** precompilation of the game's entire shader cache.

You can record and inspect your own known build without opening the game:

~~~powershell
Get-FileHash -Algorithm SHA256 .\target\release\vodka.exe
.\target\release\vodka.exe --version
powershell.exe -NoProfile -File .\tools\rebirth\core-smoke.ps1 -Action Plan
~~~

The [core inspection tool](tools/rebirth/core-smoke.ps1) also supports a verified StageOnly action with a supplied SHA-256 and a separate HostOffline CLI smoke that checks the inspection-only contract in a temporary profile. The normal executable intentionally rejects gameplay and shader-preparation commands at this stage. See [developer checks](docs/development/testing.md) for focused regression tests; upstream integrated provisioning instructions do not apply to this development checkpoint.

### 4. Compile the launcher (optional)

The Tauri launcher has a separate Cargo workspace and TypeScript/Vite frontend. First supply the approved pinned pnpm CLI script:

~~~powershell
$env:REBIRTH_PNPM_JS = Read-Host 'Absolute path to the reviewed pnpm 11.21.0 CLI .cjs or .mjs file'

node --test tools/rebirth/build.test.mjs
node tools/rebirth/build.mjs check
node tools/rebirth/build.mjs debug
~~~

The verification recipe checks the pinned tools, registry archives and frontend inputs. It builds fresh frontend assets from the local pnpm store with a frozen lock and lifecycle scripts disabled, then compiles the native launcher. Debug output: `launcher/src-tauri/target/debug/vodka-rebirth-launcher.exe`.

For the optimized launcher profile, use a clean committed checkout and run:

~~~powershell
node tools/rebirth/build.mjs release
~~~

Output: `launcher/src-tauri/target/release/vodka-rebirth-launcher.exe`. Build receipts are saved under `launcher/src-tauri/target/rebirth-evidence/`. To use a fresh native build target instead of the existing build cache, append `--clean` to the debug or release command; the build recipe checks the separate free-space requirement and writes the output path in its receipt. These commands neither produce an installer nor enable gameplay.

### 5. Internal playtest build (separate and optional)

The explicitly gated internal runner is not the normal core or a public playable build. To compile it separately from the same reviewed source:

~~~powershell
$env:VODKA_BUILD_ID = 'rebirth-internal'
cargo build --locked --offline --release -j 3 -p larp --features rebirth-playtest --bin vodka-playtest

powershell.exe -NoProfile -File .\tools\rebirth\playtest.ps1 -Action Plan
~~~

Output: `target/release/vodka-playtest.exe`. Plan is an inspection step, not a game launch.

Actual internal testing requires additional approved local inputs: the exact verified runner and matching replacement shader pack, the pinned D3D12 Agility runtime and license, the wrapper's verified vendor runtime sidecars and exact cache seed, a fresh isolated Rebirth profile, and your own legitimate compatible game installation. Those runtime prerequisites, including the pinned translation seed inventory, are not supplied by the source build or this repository. The [internal playtest wrapper](tools/rebirth/playtest.ps1) defines the required fingerprints and supported actions. If an input is unavailable or a hash does not match, stop rather than bypassing verification, downloading arbitrary DLLs, or using the old updater. Compilation is supported independently of these internal inputs.

The wrapper separates Plan, StageOnly, Verify and the explicit local-risk Run action; running the game is not part of this source-build quick start. The internal runner uses a private test profile, disables ordinary mod loading and stages no optional mods. A normal Windows process is not a security sandbox; GPU vendor runtimes may use their own system caches or networking. Do not run it against a primary game save or overwrite another port's installation.

## Development and contribution

- [Contributing](CONTRIBUTING.md) and [AGENTS.md](AGENTS.md): reproducible issues, patches, tests, engineering standards and attribution.
- [Architecture](docs/development/architecture.md) and [verification](docs/development/testing.md): code structure and focused regression checks.
- [Shader cache principles](docs/development/shader-cache.md) and [performance methodology](docs/development/performance.md): preserve compatible caches and use comparable, measured runs with visual checks. See the [changelog](CHANGELOG.md) for Rebirth-specific cache impact.
- [Local performance comparison tool](tools/rebirth/perf.mjs), [cache seed tool](tools/rebirth/cache-seed.ps1) and [launcher smoke tool](tools/rebirth/smoke-launcher.ps1): source-visible tooling for separate, controlled checks.

The inherited development guides also describe upstream deployment and preparation workflows. Those workflows are not current Rebirth install or gameplay instructions; use the source-build and inspection paths above for this development checkpoint.

Game assets and proprietary game binaries are **not included**. The repository is not a distributor of the game. Any in-game test requires your own legitimate compatible copy; keep game files, personal saves, caches, private logs and dumps out of the repository.

## License and credits

Vodka Rebirth builds on **VODKA by skuza and its contributors**. It is an independent fork and is not affiliated with the original developers or the game publisher. The project is licensed under [GPL-3.0-or-later](LICENSE); third-party code retains its own licenses and notices. See [CREDITS.md](CREDITS.md) for full upstream credits.

The [original VODKA 0.9.2 README](docs/upstream/README-0.9.2.md) is preserved as historical documentation, not as a supported Rebirth download, installation or update guide.
