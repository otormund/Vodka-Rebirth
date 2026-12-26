import test from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync as read, readdirSync} from 'node:fs'
const src = p => read(new URL('../../'+p, import.meta.url), 'utf8')
const main = src('launcher/src-tauri/src/main.rs')
test('distinct launcher identity; unchanged engine version', () => {
  const c = JSON.parse(src('launcher/src-tauri/tauri.conf.json'))
  assert.equal(c.productName,'Vodka Rebirth'); assert.equal(c.identifier,'app.otormund.vodkarebirth')
  assert.equal(c.version,'0.0.1'); assert.equal(JSON.parse(src('launcher/package.json')).version,'0.0.1'); assert.match(src('launcher/src-tauri/Cargo.toml'),/^version = "0\.0\.1"$/m); assert.equal(c.app.windows[0].title,c.productName)
  assert.match(src('crates/larp-core/src/rebirth.rs'), /VERSION: &str = "0\.0\.1"/); assert.match(src('apps/larp/Cargo.toml'), /^version = "0\.9\.2"$/m)
  assert.match(src('launcher/index.html'),/<title>Vodka Rebirth<\/title>/)
})
test('startup schedules only a configured metadata check and never a runtime install', () => {
  const ts=src('launcher/src/main.ts')
  assert.equal((ts.match(/checkForUpdates\(false\)/g) ?? []).length,1)
  assert.match(ts,/if\s*\(state\.boot\.platform\?\.updateConfigured === true\)\s*void checkForUpdates\(false\)/)
  assert.equal(ts.includes('= createRuntimeAuto()'),false)
  assert.match(src('launcher/src-tauri/src/config.rs'),/auto_runtimes: false,/)
})
test('only signed release checks and explicit forward install are registered', () => {
  const h=main.split('tauri::generate_handler![')[1].split('];')[0]
  for(const cmd of ['check_update','previous_releases','install_update'])
    assert.equal(new RegExp('(?:^|::|\\s)'+cmd+',','m').test(h),true,cmd)
  for(const cmd of ['install_runtimes','import_runtime',
    'install_compiler_ipc','check_mod_update','start_benchmark','import_saves','check_save_folder','import_launcher_settings'])
    assert.equal(new RegExp('(?:^|::|\\s)'+cmd+',','m').test(h),false,cmd)
})
test('direct core validates isolation before logging; launcher shares policy', () => {
  assert.match(src('crates/larp-core/src/config.rs'),/rebirth::validate_state_pair/)
  assert.match(src('crates/larp-core/src/rebirth_state.rs'),/resolve\(base,"data",Some\(data\)\)/)
  assert.match(src('crates/larp-core/src/rebirth_state.rs'),/resolve\(base,"cache",Some\(cache\)\)/)
  assert.match(src('launcher/src-tauri/src/platform/windows/paths.rs'),/rebirth::/)
  assert.match(src('apps/larp/src/main.rs').split('fn main() -> Result<()> {')[1].split('logging::init')[0],/Config::load\(\)\?/)
})
test('no GitHub Actions workflows are active', () => {
  const gh = new URL('../../.github/',import.meta.url)
  const active=readdirSync(gh).includes('workflows')?readdirSync(new URL('workflows/',gh)):[]
  assert.deepEqual(active.filter(f=>/\.ya?ml$/i.test(f)),[])
})

test('Windows import hardening is linked to the actual binary name',()=>{
  const name=src('launcher/src-tauri/Cargo.toml').match(/^name = "([^"]+)"/m)[1]
  assert.equal(src('launcher/src-tauri/build.rs').includes('cargo:rustc-link-arg-bin='+name+'=/DEPENDENTLOADFLAG:0x800'),true)
})

test('Play does not configure the NVIDIA driver or inherit external runtime files',()=>{
  assert.equal(src('launcher/src-tauri/src/process/runner.rs').includes('ensure_nvprofile(&config.paths.larp_exe'),false)
  const f=src('launcher/src-tauri/src/process/runtimes.rs').split('fn resolve_mfg_unlocker(')[1].split('///')[0]
  assert.equal(f.includes('game_dir.join'),false); assert.equal(f.includes('launch.mfg_unlocker.clone()'),false)
  assert.equal(src('crates/larp-gpu/src/host.rs').includes('crate::nvprofile::apply();'),false)
  assert.equal(src('apps/larp/src/main.rs').includes('larp_hle::nvprofile::command()'),false)
  assert.match(src('launcher/src-tauri/src/process/runner.rs'),/public_launch::pin_readiness/)
  assert.match(src('launcher/src-tauri/src/process/public_launch.rs'),/command\.env_clear\(\)/)
})
test('sidecar repair, instance coordination and logs use the isolated namespace',()=>{
  assert.equal(src('launcher/src-tauri/src/platform/windows/paths.rs').includes('CARGO_MANIFEST_DIR'),false)
  assert.match(src('launcher/src-tauri/src/instance.rs').split('pub fn enter(')[1].slice(0,650),/rebirth::check/)
  assert.match(src('crates/larp-core/src/config.rs'),/LARP_LOG_FILE/)
})

test('only explicit local native and VISE management, never external folders or repository actions',()=>{
  const ipc=main.split('tauri::generate_handler![')[1].split('];')[0]
  for(const c of ['toggle_mod','edit_mod_profile','toggle_vise','toggle_vise_item']) assert.equal(new RegExp('(?:^|::|\\s)'+c+',','m').test(ipc),true,c)
  for(const c of ['link_mod','check_mods_dir','check_mod_update']) assert.equal(new RegExp('(?:^|::|\\s)'+c+',','m').test(ipc),false,c)
  assert.match(main,/mods::local::list\(/)
  assert.match(main,/fn toggle_vise\(state: State<[^>]+>, enabled: bool\)/)
  assert.match(main,/fn toggle_vise_item\(state: State<[^>]+>, kind: String, name: String, enabled: bool\)/)
  assert.match(main,/mods::local::set_vise_enabled\(&state.base, enabled\)/)
  assert.match(main,/mods::local::set_vise_item_enabled\(&state.base, &kind, &name, enabled\)/)
  const gate=src('launcher/src-tauri/src/foundation.rs')
  assert.match(gate,/command == "toggle_vise"/)
  assert.match(gate,/command == "toggle_vise_item"/)
  assert.match(gate,/command == "open_mods_folder"/)
  assert.match(src('launcher/src-tauri/src/config.rs'),/disable_native_mods: true,/)
  assert.equal(src('launcher/src-tauri/src/mods.rs').includes('resolve_extra(config, env::var_os('),false)
  assert.match(src('launcher/src-tauri/src/instance.rs').split('fn lock_file(path: &Path)')[1].slice(0,200),/rebirth::check\(path\)/)
  assert.match(src('launcher/src-tauri/src/instance/lease.rs').split('let file = open_with(|write| {')[1].slice(0,180),/rebirth::check\(path\)/)
})
test('native mod consent is an explicit request bound to reviewed bytes and build, not general settings',()=>{
  const ipc=main.split('tauri::generate_handler![')[1].split('];')[0]
  for(const c of ['native_mod_status','preview_native_mods','confirm_native_mods','revoke_native_mods']) assert.equal(new RegExp('(?:^|::|\\s)'+c+',','m').test(ipc),true,c)
  const gate=src('launcher/src-tauri/src/foundation.rs')
  assert.match(gate,/command == "confirm_native_mods"/)
  assert.match(gate,/acceptedRisk/)
  assert.match(gate,/inventoryDigest/)
  assert.match(gate,/buildId/)
  assert.match(main,/mods::consent::revoke\(&state.base\)/)
  assert.doesNotMatch(src('launcher/src-tauri/src/config.rs'), /native_mods_consent/)
})
test('direct CLI also gates title, pipeline and profile operations before driver initialization',()=>{
  const early=src('apps/larp/src/main.rs').split('let cli = Cli::try_parse();')[1].split('logging::init()')[0]
  assert.match(early,/foundation_allows/)
})
test('Rebirth update metadata and forward installation use the authenticated GitHub channel', () => {
  const updater=src('launcher/src-tauri/src/updater.rs')
  const history=src('launcher/src-tauri/src/updater/history.rs')
  const github=src('launcher/src-tauri/src/updater/github.rs')
  const platform=src('launcher/src-tauri/src/platform/mod.rs')
  assert.doesNotMatch(history, /client\.get\(|\.send\(\)/)
  assert.doesNotMatch(updater, /Client::builder\(/)
  assert.match(main, /\("releases", "https:\/\/github\.com\/otormund\/Vodka-Rebirth\/releases"\)/)
  for (const endpoint of ['RELEASE_API','RELEASE_HOST','RELEASE_PAGE'])
    assert.match(updater,new RegExp('#\\[cfg\\(test\\)\\]\\s*const '+endpoint+':'))
  for (const command of ['release','rollback','previous_releases'])
    assert.match(history,new RegExp('fn '+command+'\\([^)]*\\)[^{]*\\{\\s*bail!\\('))
  assert.match(updater,/pub fn check\(\)[^{]*\{[^}]*github::check_authenticated\(\)/s)
  assert.match(updater,/pub fn previous_releases\(\)[^{]*\{[^}]*github::previous_authenticated\(\)/s)
  assert.match(updater,/fn install_and_restart\([^)]*\)[^{]*\{\s*bail!\(/s)
  assert.match(github,/https:\/\/api\.github\.com\/repos\/otormund\/Vodka-Rebirth\/releases/)
  assert.doesNotMatch(github,/git\.gtahub\.st|git\.vodka\.build|skuza-oss|lucia\.st/)
  for(const name of ['check_authenticated','previous_authenticated','confirm_authenticated']) {
    const body=github.split(`fn ${name}(`)[1].split('\n}')[0]
    assert.ok(body.indexOf('pinned_key()?') >= 0 && body.indexOf('pinned_key()?') < body.indexOf('Http::new()?'),name)
  }
  assert.match(platform,/const UPDATES: bool = false/)
  assert.match(platform,/update_install_ready: crate::updater::install_ready\(base, &c.paths.larp_exe\)/)
})

test('forward update binds explicit tag and digest to the local runner, frozen until handoff', () => {
  const body=main.split('async fn install_update(')[1].split('/// Community links')[0]
  assert.match(body,/tag: String,\s*manifest_sha256: String,/)
  assert.doesNotMatch(body,/larp_exe: PathBuf|version: Option|install_and_restart/)
  assert.match(body,/freeze_for_update\(&state,/)
  assert.match(body,/rebirth::runner\(&state.base\)/)
  assert.match(body,/begin_authenticated_forward\(&state.base, &exe, &tag, &manifest_sha256\)/)
  assert.match(body,/if result.is_ok\(\)\s*\{\s*app.exit\(0\)/)
})