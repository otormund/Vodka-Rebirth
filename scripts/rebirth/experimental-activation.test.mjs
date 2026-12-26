import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
const src = path => readFileSync(new URL('../../'+path, import.meta.url), 'utf8')

test('experimental activation requires a separate exact signed-lane consent request', () => {
  const main = src('launcher/src-tauri/src/main.rs')
  const ipc = main.split('tauri::generate_handler![')[1].split('];')[0]
  for (const command of ['experimental_activation_status','preview_experimental_activation','confirm_experimental_activation','revoke_experimental_activation']) assert.match(ipc,new RegExp(`\\b${command},`))
  const gate = src('launcher/src-tauri/src/foundation.rs')
  const consent = gate.split('if command == "confirm_experimental_activation"')[1].split('\n    if ')[0]
  assert.match(consent,/map\.len\(\) == 5/)
  for (const key of ['runtimeId','buildId','sha256','licenseAccepted','riskAccepted']) assert.ok(consent.includes(`"${key}"`))
  assert.match(consent,/Lane::parse/)
  const worker = main.split('async fn download_experimental_runtime(')[1].split('#[tauri::command]')[0]
  assert.doesNotMatch(worker,/experimental_activation::(?:confirm|activate)|write_approval/)
})

test('only Play retains the exact selected signed lane and never forwards an experimental path', () => {
  const runner = src('launcher/src-tauri/src/process/runner.rs')
  assert.match(runner,/let experimental_selection = if kind == Kind::Play/)
  assert.match(runner,/experimental_activation::approved_launch/)
  assert.match(runner,/thread::spawn\(move \|\| \{[\s\S]*experimental_selection\.as_ref\(\)/)
  const sanitizer=src('launcher/src-tauri/src/process/public_launch.rs')
  assert.match(sanitizer,/REBIRTH_EXPERIMENTAL_RUNTIME/)
  assert.match(sanitizer,/kind == Kind::Play \|\| experimental_selection\.is_none\(\)/)
  assert.match(sanitizer,/command\.env\("REBIRTH_EXPERIMENTAL_RUNTIME", selection\.lane\.id\(\)\)/)
})
