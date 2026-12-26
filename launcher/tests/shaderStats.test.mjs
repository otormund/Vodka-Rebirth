import assert from 'node:assert/strict'
import test from 'node:test'
import { ShaderStats } from '../src/shaderStats.ts'

test('pipeline reuse is distinct from shader hits and never guessed from the total', () => {
  const stats = new ShaderStats()
  assert.ok(stats.ingest('pipelines    0 reused, 25746 created'))
  assert.ok(stats.ingest('prepared 25758/25985 shaders (23920 cached, 1832 newly translated, 25746 pipelines, 227 skipped)'))
  assert.equal(stats.cached, 23920)
  assert.match(stats.summary(false, undefined, 'en'), /Pipelines 25,746 \(Reused 0\)/)
  stats.ingest('prepared 2/2 shaders (1 cached, 1 newly translated, 2 pipelines, 0 skipped)')
  assert.equal(stats.reusedPipelines, null)
})

test('ETA excludes scanning, adapts to recent throughput and resets after a pause or restart', () => {
  const s = new ShaderStats()
  assert.equal(s.remainingMs(100, 1000, 90000), null)
  assert.equal(s.remainingMs(200, 1000, 100000), 80000)
  assert.equal(s.remainingMs(300, 1000, 120000), 105000)
  assert.equal(s.remainingMs(350, 1000, 130000), 130000)
  assert.equal(s.remainingMs(350, 1000, 161000), null)
  assert.equal(s.remainingMs(360, 1000, 163000), 128000)
  assert.equal(s.remainingMs(0, 1000, 164000), null)
  assert.equal(s.remainingMs(1000, 1000, 165000), null)
})

test('compile limits change and recover without replacing preparation progress', () => {
  const stats = new ShaderStats()
  stats.ingest('PROGRESS 2/5')
  for (const reason of ['commit', 'ram']) {
    for (const workers of [2, 1]) {
      assert.ok(stats.ingest(`COMPILE_LIMIT ${reason} ${workers}`))
      assert.deepEqual(stats.compileLimit, { reason, workers })
      assert.equal(stats.summary(false), 'Shader preparation incomplete · Processed 2 / 5')
    }
  }
  for (const text of ['COMPILE_LIMIT ram 0', 'COMPILE_LIMIT commit 3', 'COMPILE_LIMIT none 1',
    'COMPILE_LIMIT other 2', 'log: COMPILE_LIMIT none 0', 'COMPILE_LIMIT ram 2 extra']) {
    assert.equal(stats.ingest(text), false)
    assert.deepEqual(stats.compileLimit, { reason: 'ram', workers: 1 })
  }
  assert.ok(stats.ingest('COMPILE_LIMIT none 0'))
  assert.equal(stats.compileLimit, null)
  stats.ingest('COMPILE_LIMIT commit 2')
  stats.ingest('prepared 5/5 shaders (1 cached, 4 newly translated, 4 pipelines, 0 skipped)')
  assert.equal(stats.compileLimit, null)
  assert.equal(stats.pipelines, 4)
})

test('cold and warm runs process the same containers and count skips separately', () => {
  for (const [cached, translated] of [[0, 25753], [25753, 0]]) {
    const stats = new ShaderStats()
    stats.ingest('PROGRESS 25985/25985')
    const line = 'prepared     25753/25985 shaders (' + cached + ' cached, ' + translated + ' newly translated, 25753 pipelines, 232 skipped)'
    stats.ingest(line)
    stats.ingest(line)
    assert.equal(stats.done, 25985)
    assert.equal(stats.total, 25985)
    assert.equal(stats.pipelines, 25753)
    assert.equal(stats.skipped, 232)
    assert.ok(stats.summary(false).includes('Cached ' + cached.toLocaleString()))
    assert.ok(stats.summary(false).includes('Newly translated ' + translated.toLocaleString()))
  }
})

test('compatibility output reports translations and per-stage pipelines, not cache hits', () => {
  const stats = new ShaderStats()
  stats.ingest('containers   42 (7 duplicates skipped)')
  stats.ingest('programs     31 translated of 35 (540 IR instructions)')
  stats.ingest('DXIL         13 emitted of 15 vertex and pixel programs; 13 validated, 11 pipelines')
  stats.ingest('             5 emitted of 5 compute programs; 5 validated, 5 pipelines')
  assert.equal(stats.summary(false), 'Shader preparation finished · Translated 31 / 35 · Pipelines 16')
})

test('partial and interrupted runs retain progress without inventing counts', () => {
  const stats = new ShaderStats()
  stats.ingest('PROGRESS 2/5')
  assert.equal(stats.summary(false), 'Shader preparation incomplete · Processed 2 / 5')
  stats.ingest('PROGRESS 5/5')
  assert.equal(stats.summary(true), 'Shader preparation incomplete · Processed 5 / 5')
  assert.equal(new ShaderStats().summary(true), 'Shader preparation incomplete')
})

test('zero containers and explicit legacy counters keep their zeroes', () => {
  const stats = new ShaderStats()
  stats.ingest('PROGRESS 0/0')
  stats.ingest('prepared     0/0 shaders (no shader containers found)')
  assert.equal(stats.summary(false), 'Shader preparation finished · Processed 0 / 0')
  stats.ingest('cache hits=0 pipelines=0')
  assert.equal(stats.summary(false), 'Shader preparation finished · Processed 0 / 0 · Cached 0 · Pipelines 0')
})

test('a final prepared report supersedes compatibility progress and can be relabeled', () => {
  const stats = new ShaderStats()
  stats.ingest('programs 3 translated of 5')
  assert.equal(stats.label, 'Translated')
  stats.ingest('prepared 4/5 shaders (1 cached, 3 newly translated, 4 pipelines, 1 skipped)')
  assert.equal(stats.summary(false, text => '[' + text + ']', 'en'),
    '[Shader preparation finished] · [Processed] 5 / 5 · [Cached] 1 · [Newly translated] 3 · [Pipelines] 4 · [Skipped] 1')
  assert.equal(stats.label, 'Processed')
  assert.ok(stats.summary(false).includes('Processed 5 / 5'))
})
test('new session counters distinguish prior history reuse, same-session dedup and shader cache hits', () => {
  const stats = new ShaderStats()
  assert.ok(stats.ingest('pipelines    5 reused, 4 created'))
  assert.equal(stats.pipelines, 9)
  assert.match(stats.summary(false, undefined, 'en'), /Pipelines 9 \(Reused 5\)/)
  assert.ok(stats.ingest('pipeline_session history_reused=3 deduplicated=2 created=4'))
  const prepared = 'prepared 10/10 shaders (6 cached, 4 newly translated, 9 pipelines, 0 skipped)'
  for (let i = 0; i < 2; ++i) assert.ok(stats.ingest(prepared))
  const summary = stats.summary(false, undefined, 'en')
  assert.equal(stats.cached, 6)
  assert.equal(stats.pipelines, 9)
  assert.equal(stats.reusedPipelines, 5)
  assert.match(summary, /Cached 6.*Newly translated 4.*Pipelines 9 \(History reused 3 · Deduplicated 2\)/)
  assert.doesNotMatch(summary, /Pipelines 9 \(Cached/)
  assert.ok(stats.ingest('pipeline_session history_reused=3 deduplicated=2 created=4'))
  assert.equal(stats.summary(false, undefined, 'en'), summary)
})

test('session breakdown accepts valid out-of-order reports, even when all reuse counts are zero', () => {
  for (const order of [
    ['pipeline_session history_reused=0 deduplicated=0 created=7', 'pipelines 0 reused, 7 created', 'prepared 7/7 shaders (0 cached, 7 newly translated, 7 pipelines, 0 skipped)'],
    ['prepared 7/7 shaders (0 cached, 7 newly translated, 7 pipelines, 0 skipped)', 'pipeline_session history_reused=0 deduplicated=0 created=7', 'pipelines 0 reused, 7 created'],
  ]) {
    const stats = new ShaderStats()
    for (const report of order) assert.ok(stats.ingest(report), report)
    assert.match(stats.summary(false, undefined, 'en'), /Pipelines 7 \(History reused 0 · Deduplicated 0\)/)
  }
})

test('malformed and conflicting session lines do not mutate published counters', () => {
  const stats = new ShaderStats()
  stats.ingest('pipelines 5 reused, 4 created')
  const before = stats.summary(false, undefined, 'en')
  for (const line of [
    'pipeline_session history_reused=-1 deduplicated=6 created=4',
    'pipeline_session history_reused=3.5 deduplicated=1 created=4',
    'pipeline_session history_reused=9007199254740992 deduplicated=0 created=0',
    'pipeline_session history_reused=9007199254740991 deduplicated=1 created=0',
    'pipeline_session history_reused=3 deduplicated=2 created=4 extra',
    'pipeline_session deduplicated=2 history_reused=3 created=4',
    'pipeline_session history_reused=3 deduplicated=2',
    'pipeline_session history_reused=3 deduplicated=2 created=4 pipelines=999 cache hits=99',
    'pipeline_session history_reused=1 deduplicated=3 created=5',
    'pipeline_session history_reused=3 deduplicated=2 created=3',
    'pipelines 5 reused, junk created',
  ]) {
    assert.equal(stats.ingest(line), false, line)
    assert.equal(stats.summary(false, undefined, 'en'), before, line)
  }
  assert.ok(stats.ingest('pipeline_session history_reused=3 deduplicated=2 created=4'))
  const good = stats.summary(false, undefined, 'en')
  assert.equal(stats.ingest('pipeline_session history_reused=2 deduplicated=3 created=4'), false)
  assert.equal(stats.summary(false, undefined, 'en'), good)
})

test('aggregate and final reports reconcile out-of-order detail without claiming stale cache reuse', () => {
  const stats = new ShaderStats()
  assert.ok(stats.ingest('pipeline_session history_reused=3 deduplicated=2 created=4'))
  // Aggregate with the same total but a different reuse/creation count cannot describe that breakdown.
  assert.ok(stats.ingest('pipelines 4 reused, 5 created'))
  assert.match(stats.summary(false, undefined, 'en'), /Pipelines 9 \(Reused 4\)/)
  assert.doesNotMatch(stats.summary(false), /History reused|Deduplicated/)
  assert.ok(stats.ingest('pipeline_session history_reused=1 deduplicated=3 created=5'))
  assert.match(stats.summary(false, undefined, 'en'), /History reused 1 · Deduplicated 3/)
  // The final prepared summary wins, removing categories that no longer reconcile.
  assert.ok(stats.ingest('prepared 10/10 shaders (6 cached, 4 newly translated, 8 pipelines, 0 skipped)'))
  assert.equal(stats.pipelines, 8)
  assert.equal(stats.reusedPipelines, null)
  assert.doesNotMatch(stats.summary(false), /Reused|History reused|Deduplicated/)
  assert.equal(stats.ingest('pipeline_session history_reused=1 deduplicated=3 created=5'), false)
  assert.equal(stats.ingest('pipelines 4 reused, 5 created'), false)
  assert.equal(stats.ingest('DXIL 1 emitted; 1 validated, 1 pipelines'), false)
  assert.equal(stats.ingest('cache hits=99 pipelines=99'), false)
  assert.equal(stats.cached, 6)
  assert.equal(stats.pipelines, 8)
  assert.ok(stats.ingest('pipeline_session history_reused=1 deduplicated=2 created=5'))
  assert.match(stats.summary(false, undefined, 'en'), /Pipelines 8 \(History reused 1 · Deduplicated 2\)/)
})
