// "PROGRESS" counts all containers. "prepared" counts successful containers
// in its numerator and lists skipped containers separately.
export class ShaderStats {
  done: number | null = null
  total: number | null = null
  cached: number | null = null
  newlyTranslated: number | null = null
  pipelines: number | null = null
  // The legacy aggregate is total reuse, not necessarily persistent cache.
  reusedPipelines: number | null = null
  private aggregatePipelines: { reused: number; created: number } | null = null
  private pipelineSession: { history: number; deduplicated: number; created: number } | null = null
  private preparedPipelineTotal: number | null = null
  skipped: number | null = null
  compatibility = false
  private samples: { done: number, at: number }[] = []
  private sampleTotal = 0
  private sampleMode = false

  // Discovery runs concurrently with compilation. Only measure throughput
  // after the scanner publishes an exact total, using recent progress.
  remainingMs(done: number, total: number, now: number): number | null {
    const samples = this.samples
    const last = samples[samples.length - 1]
    if (total !== this.sampleTotal || this.compatibility !== this.sampleMode ||
        (last && (done < last.done || now < last.at || now - last.at > 30000))) {
      samples.length = 0
    }
    this.sampleTotal = total
    this.sampleMode = this.compatibility
    if (done >= total || done < 0) {
      samples.length = 0
      return null
    }
    const tail = samples[samples.length - 1]
    if (!tail || (done > tail.done && now - tail.at >= 1000)) samples.push({ done, at: now })
    while (samples.length > 1 && now - samples[0].at > 30000) samples.shift()
    const first = samples[0]
    const elapsed = now - first.at
    if (elapsed < 2000 || done <= first.done) return null
    return Math.ceil(elapsed * (total - done) / (done - first.done) / 1000) * 1000
  }
  compileLimit: { reason: 'commit' | 'ram', workers: number } | null = null

  ingest(text: string): boolean {
    // This is the cap for new work, independent of progress and the size of the worker pool.
    if (text === 'COMPILE_LIMIT none 0') {
      this.compileLimit = null
      return true
    }
    const limit = text.match(/^COMPILE_LIMIT (commit|ram) ([12])$/)
    if (limit) {
      this.compileLimit = { reason: limit[1] === 'commit' ? 'commit' : 'ram', workers: Number(limit[2]) }
      return true
    }

    const pipelineReport = text.match(/^\s*pipelines\s+(\d+) reused, (\d+) created\s*$/)
    if (pipelineReport) {
      const [reused, created] = pipelineReport.slice(1).map(Number)
      const count = reused + created
      if (![reused, created, count].every(Number.isSafeInteger) ||
          (this.preparedPipelineTotal != null && this.preparedPipelineTotal !== count)) return false
      const session = this.pipelineSession
      if (session && (session.history + session.deduplicated !== reused || session.created !== created)) {
        this.pipelineSession = null
      }
      this.aggregatePipelines = { reused, created }
      this.reusedPipelines = reused
      this.pipelines = count
      return true
    }
    // An invalid aggregate must not fall through to the legacy per-stage parser.
    if (/^\s*pipelines\s+\S+\s+reused\b/i.test(text)) return false
    const report = text.match(/^\s*pipeline_session history_reused=(\d+) deduplicated=(\d+) created=(\d+)\s*$/)
    if (report) {
      const [history, deduplicated, created] = report.slice(1).map(Number)
      const reused = history + deduplicated
      const count = reused + created
      if (![history, deduplicated, created, reused, count].every(Number.isSafeInteger) ||
          (this.preparedPipelineTotal != null && this.preparedPipelineTotal !== count)) return false
      const aggregate = this.aggregatePipelines
      if (aggregate && (aggregate.reused !== reused || aggregate.created !== created)) return false
      const previous = this.pipelineSession
      if (previous && (previous.history !== history || previous.deduplicated !== deduplicated ||
          previous.created !== created)) return false
      this.pipelineSession = { history, deduplicated, created }
      this.reusedPipelines = reused
      this.pipelines = count
      return true
    }
    if (/^\s*pipeline_session\b/i.test(text)) return false
    const prepared = text.match(/^\s*prepared\s+(\d+)\/(\d+) shaders \((\d+) cached, (\d+) newly translated, (\d+) pipelines, (\d+) skipped\)/i)
    if (prepared) {
      const [ok, total, cached, translated, pipelines, skipped] = prepared.slice(1).map(Number)
      if (![ok, total, cached, translated, pipelines, skipped, ok + skipped].every(Number.isSafeInteger)) return false
      this.compileLimit = null
      this.compatibility = false
      this.done = ok + skipped
      this.total = total
      this.cached = cached
      this.newlyTranslated = translated
      if (this.pipelines !== pipelines) {
        this.reusedPipelines = null
        this.aggregatePipelines = null
        this.pipelineSession = null
      }
      this.preparedPipelineTotal = pipelines
      this.pipelines = pipelines
      this.skipped = skipped
      return true
    }

    const progress = text.match(/^\s*PROGRESS\s+(\d+)\/(\d+)/i)
    const counts = progress ?? text.match(/^\s*programs\s+(\d+)\s+translated\s+of\s+(\d+)/i)
    if (counts) {
      this.done = Number(counts[1])
      this.total = Number(counts[2])
      this.compatibility = !progress
      return true
    }

    // Legacy translate reports pipelines per stage. Duplicate input containers
    // say nothing about disk cache hits.
    const hits = text.match(/\b(?:cached|cache\s*hits?)[=:\s]+(\d+)/i)
    const pipes = text.match(/\bpipelines[=:\s]+(\d+)/i)
    const stage = text.match(/\bvalidated,\s+(\d+) pipelines\b/i)
    if (this.preparedPipelineTotal != null) return false
    if (hits) this.cached = Number(hits[1])
    // Delayed compatibility-stage counters cannot override a final aggregate
    // or a validated session report.
    const hasReport = this.aggregatePipelines != null || this.pipelineSession != null
    if (!hasReport) {
      if (pipes) this.pipelines = Number(pipes[1])
      else if (stage) this.pipelines = (this.pipelines ?? 0) + Number(stage[1])
    }
    return !!(hits || (!hasReport && (pipes || stage)))
  }

  get label(): string {
    return this.compatibility ? 'Translated' : 'Processed'
  }

  summary(interrupted: boolean, t: (text: string) => string = text => text, locale?: string): string {
    const incomplete = interrupted || (!this.compatibility && this.done != null && this.total != null && this.done < this.total)
    const parts = [incomplete ? t('Shader preparation incomplete') : t('Shader preparation finished')]
    if (this.done != null && this.total != null) {
      parts.push(t(this.label) + ' ' + this.done.toLocaleString(locale) + ' / ' + this.total.toLocaleString(locale))
    }
    if (this.cached != null) parts.push(t('Cached') + ' ' + this.cached.toLocaleString(locale))
    if (this.newlyTranslated != null) parts.push(t('Newly translated') + ' ' + this.newlyTranslated.toLocaleString(locale))
    if (this.pipelines != null) {
      const session = this.pipelineSession
      const reuse = session
        ? ' (' + t('History reused') + ' ' + session.history.toLocaleString(locale) +
          ' · ' + t('Deduplicated') + ' ' + session.deduplicated.toLocaleString(locale) + ')'
        : this.reusedPipelines == null ? '' : ' (' + t('Reused') + ' ' + this.reusedPipelines.toLocaleString(locale) + ')'
      parts.push(t('Pipelines') + ' ' + this.pipelines.toLocaleString(locale) + reuse)
    }
    if (this.skipped != null) parts.push(t('Skipped') + ' ' + this.skipped.toLocaleString(locale))
    return parts.join(' · ')
  }
}
