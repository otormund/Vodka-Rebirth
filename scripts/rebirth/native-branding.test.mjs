import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import assert from 'node:assert/strict'
const src = (path) => readFileSync(new URL('../../launcher/src-tauri/'+path, import.meta.url), 'utf8')

test('native current-product messages and metadata consistently name Vodka Rebirth', () => {
  const conf = JSON.parse(src('tauri.conf.json'))
  assert.equal(conf.productName, 'Vodka Rebirth')
  assert.equal(conf.app.windows[0].title, 'Vodka Rebirth')
  assert.equal(conf.identifier, 'app.otormund.vodkarebirth')
  for (const [file, expected] of [
    ['src/instance.rs','Vodka Rebirth is restarting after an update'],
    ['src/instance/lease.rs','This Vodka Rebirth installation is already in use'],
    ['src/config.rs','Check the Vodka Rebirth core'],
    ['src/quick_play.rs','Another Vodka Rebirth installation is already open'],
    ['src/save_import.rs','Your previous Vodka Rebirth saves'],
    ['src/process/diagnose.rs','internal Vodka Rebirth error'],
    ['src/platform/windows/desktop.rs','Vodka Rebirth Launcher'],
    ['src/platform/windows/checks.rs','NVIDIA shader cache for Vodka Rebirth'],
    ['src/pcsetup/shaders.rs','restart Vodka Rebirth to use the bundled shaders'],
    ['src/platform/linux/shortcut.rs','Name=Vodka Rebirth'],
  ]) assert.ok(src(file).includes(expected), file+' lacks '+expected)
  const locales = src('src/instance/startup.rs').split('pub(super) fn busy_message')[1].split('#[test]')[0]
  assert.doesNotMatch(locales,/\bVODKA\b/)
  assert.equal((locales.match(/Vodka Rebirth/g) ?? []).length, 15)
})

test('native rebranding preserves original engine protocol and historical migration context', () => {
  assert.ok(src('src/main.rs').includes('VODKA-BUILD-ID:'))
  assert.ok(src('src/process/runner.rs').includes('strip_prefix("VODKA log: ")'))
  assert.ok(src('src/process/evidence.rs').includes('Error: VODKA requires Direct3D 12 enhanced barriers'))
  assert.ok(src('src/pcsetup.rs').includes('VODKA {version} (build {id})'))
  assert.ok(src('src/pcsetup/shaders.rs').includes('older VODKA release'))
  assert.ok(src('src/shortcut.rs').includes('VODKA (quick play).lnk'))
  assert.ok(src('src/platform/linux/shortcut.rs').includes('X-VODKA-QuickPlay=true'))
  assert.ok(src('src/platform/windows/approval.rs').includes('Software\\VODKA\\PcSetup'))
})