import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'

const read = file => readFileSync(new URL('../../' + file, import.meta.url), 'utf8')
const main = read('launcher/src-tauri/src/main.rs')
const gate = read('launcher/src-tauri/src/foundation.rs')
const handler = main.split('tauri::generate_handler![')[1].split('];')[0]

test('manual official runtime command is registered while arbitrary runtime operations remain absent', () => {
  assert.match(handler, /\binstall_official_runtime,/)
  assert.match(handler, /\binstall_dlss_sr,/)
  for (const cmd of ['install_runtimes', 'import_runtime', 'begin_runtime_batch'])
    assert.doesNotMatch(handler, new RegExp('\\b' + cmd + ','))
  const worker = main.split('async fn install_official_runtime(')[1].split('#[tauri::command]')[0]
  assert.match(worker, /license_accepted/)
  assert.match(worker, /rebirth_official::allowed_id/)
  assert.match(worker, /runtime_operation\(&state, &larp_exe, false/)
  assert.match(worker, /rebirth_official::install/)
})

test('official runtime IPC requires exact keys and fixed allowlisted license links', () => {
  assert.ok(gate.includes('if command == "install_official_runtime"'), 'missing guarded route')
  const branch = gate.split('if command == "install_official_runtime"')[1].split('\n    if ')[0]
  assert.match(branch, /map\.len\(\) == 3/)
  for (const key of ['larpExe', 'runtimeId', 'licenseAccepted'])
    assert.ok(branch.includes('"' + key + '"'), key)
  assert.match(branch, /rebirth_official::allowed_id/)
  for (const alias of ['agility-license', 'sdl-license', 'fsr-license', 'xess-license', 'streamline-license', 'streamline-release', 'streamline-notices']) {
    assert.ok(main.includes('("' + alias + '", "https://'), alias)
    assert.ok(gate.includes('"' + alias + '"'), alias)
  }
})
