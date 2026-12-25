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
test('startup never schedules an update or runtime install', () => {
  const ts=src('launcher/src/main.ts')
  assert.equal(ts.includes('checkForUpdates(false)'),false); assert.equal(ts.includes('= createRuntimeAuto()'),false)
  assert.match(src('launcher/src-tauri/src/config.rs'),/auto_runtimes: false,/)
})
test('legacy installation and update endpoints are not registered', () => {
  const h=main.split('tauri::generate_handler![')[1].split('];')[0]
  for(const cmd of ['install_runtimes','import_runtime','install_update','check_update','previous_releases',
    'install_compiler_ipc','check_mod_update','start_benchmark','import_saves','import_save_slots','import_launcher_settings'])
    assert.equal(new RegExp('(?:^|::|\\s)'+cmd+',','m').test(h),false,cmd)
})
test('direct core validates isolation before logging; launcher shares policy', () => {
  assert.match(src('crates/larp-core/src/config.rs'),/rebirth::state_path/)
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
  assert.match(src('launcher/src-tauri/src/main.rs'),/Play and shader preparation are locked/)
})
test('sidecar repair, instance coordination and logs use the isolated namespace',()=>{
  assert.equal(src('launcher/src-tauri/src/platform/windows/paths.rs').includes('CARGO_MANIFEST_DIR'),false)
  assert.match(src('launcher/src-tauri/src/instance.rs').split('pub fn enter(')[1].slice(0,650),/rebirth::check/)
  assert.match(src('crates/larp-core/src/config.rs'),/LARP_LOG_FILE/)
})

test('no startup mod mutations, inherited mods or unguarded lock opens',()=>{
  const ipc=main.split('tauri::generate_handler![')[1].split('];')[0]
  for(const c of ['toggle_mod','toggle_vise','toggle_vise_item','edit_mod_profile','link_mod']) assert.equal(new RegExp('(?:^|::|\\s)'+c+',','m').test(ipc),false,c)
  assert.equal(src('launcher/src-tauri/src/mods.rs').includes('resolve_extra(config, env::var_os('),false)
  assert.match(src('launcher/src-tauri/src/instance.rs').split('fn lock_file(path: &Path)')[1].slice(0,200),/rebirth::check\(path\)/)
  assert.match(src('launcher/src-tauri/src/instance/lease.rs').split('let file = open_with(|write| {')[1].slice(0,180),/rebirth::check\(path\)/)
})
test('direct CLI also gates title, pipeline and profile operations before driver initialization',()=>{
  const early=src('apps/larp/src/main.rs').split('let cli = Cli::try_parse();')[1].split('let low_memory')[0]
  assert.match(early,/foundation_allows/)
})
test('Rebirth updater has no release transport, including manual and rollback checks', () => {
  const updater=src('launcher/src-tauri/src/updater.rs')
  const history=src('launcher/src-tauri/src/updater/history.rs')
  assert.doesNotMatch(history, /client\.get\(|\.send\(\)/)
  assert.doesNotMatch(updater, /Client::builder\(/)
  assert.doesNotMatch(main, /\("releases", "https?:/)
  for (const endpoint of ['RELEASE_API','RELEASE_HOST','RELEASE_PAGE'])
    assert.match(updater,new RegExp('#\\[cfg\\(test\\)\\]\\s*const '+endpoint+':'))
  for (const command of ['release','rollback','previous_releases'])
    assert.match(history,new RegExp('fn '+command+'\\([^)]*\\)[^{]*\\{\\s*bail!\\('))
})
