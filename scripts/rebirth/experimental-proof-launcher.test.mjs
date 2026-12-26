import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
const src = path => readFileSync(new URL('../../launcher/src-tauri/src/'+path, import.meta.url),'utf8')
test('proof capability is generated after public child sanitization and before the actual spawn', () => {
  const runner=src('process/runner.rs').split('fn execute(')[1]
  const gate=runner.indexOf('public_launch::sanitize_command(')
  const bind=runner.indexOf('experimental_proof::prepare(')
  const spawn=runner.indexOf('RunningChild::spawn(')
  assert.ok(gate>=0 && bind>gate && spawn>bind)
  assert.match(src('process/public_launch.rs'), /"REBIRTH_EXPERIMENTAL_PROOF_NONCE"/)
})
test('only current proof transitions appear as process status, not persisted log input', () => {
  const process=src('process.rs')
  const runner=src('process/runner.rs')
  assert.match(process,/working_experimental_runtime: Option<String>/)
  assert.match(runner,/experimental_proof::is_reserved_record/)
  assert.match(runner,/set_working_experimental_runtime/)
  assert.match(runner,/status\.working_experimental_runtime\s*=\s*None/)
  const proof=src('process/experimental_proof.rs')
  assert.match(proof,/REBIRTH_EXPERIMENTAL_PROOF_V1/)
  assert.match(proof,/Duration::from_secs\(7\)/)
  assert.match(proof,/line\.source\s*==\s*"stdout"/)
  assert.doesNotMatch(proof,/read_to_string|File::open|launcher\.log/)
})
