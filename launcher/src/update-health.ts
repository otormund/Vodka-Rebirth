// Private renderer adapter. Only the authenticated worker's isolated Tauri
// health window injects the one-time marker and accepts this IPC; ordinary
// startup never uses this branch. No application bootstrap is called here.
export const HEALTH_MARKER = '__REBIRTH_HEALTH_ONLY__'
const HEALTH_COMMAND = 'rebirth_health_ready'
const HEALTH_PROTOCOL = 1
const HEALTH_ORIGIN = 'http://tauri.localhost'
const HEALTH_ROOT = HEALTH_ORIGIN + '/'
const HEALTH_INDEX = HEALTH_ROOT + 'index.html'

interface HealthFrontendDeps {
  document: Pick<Document, 'title' | 'readyState' | 'querySelector'>
  locationHref: string
  cssValue: (name: string) => string
  invoke: (command: typeof HEALTH_COMMAND, payload: { protocol: 1; proof: string }) => Promise<unknown>
}

/** False is returned only for an absent marker; malformed health startup fails closed. */
export async function runHealthFrontend(marker: unknown, deps: HealthFrontendDeps): Promise<boolean> {
  if (marker === undefined) return false
  if (!marker || typeof marker !== 'object' || Array.isArray(marker)) throw Error('Invalid health marker')
  const data = marker as Record<string, unknown>
  if (Reflect.ownKeys(data).length !== 2 || !Object.hasOwn(data, 'protocol') || !Object.hasOwn(data, 'proof')
    || data.protocol !== HEALTH_PROTOCOL || typeof data.proof !== 'string'
    || !/^[0-9a-f]{32}$/.test(data.proof) || /^0+$/.test(data.proof)) throw Error('Invalid health marker')

  if (deps.locationHref !== HEALTH_ROOT && deps.locationHref !== HEALTH_INDEX) throw Error('Invalid embedded health origin')
  const { document } = deps
  const app = document.querySelector<HTMLDivElement>('#app')
  const splash = document.querySelector<HTMLDivElement>('#boot-splash')
  const script = document.querySelector<HTMLScriptElement>('script[type="module"][src]')
  if (document.title !== 'Vodka Rebirth' || document.readyState === 'loading'
    || app?.tagName !== 'DIV' || splash?.tagName !== 'DIV' || !script?.src) {
    throw Error('Embedded health frontend document did not load')
  }
  let bundledScript: URL
  try { bundledScript = new URL(script.src, deps.locationHref) }
  catch { throw Error('Invalid embedded health module') }
  if (bundledScript.origin !== HEALTH_ORIGIN || bundledScript.search || bundledScript.hash
    || !/^\/assets\/[A-Za-z0-9_.-]+\.js$/.test(bundledScript.pathname)
    || !deps.cssValue('--accent').trim() || !deps.cssValue('--font-sans').trim()) {
    throw Error('Embedded health frontend bundle or style did not load')
  }

  // The signed entry module and its styles are evaluated, but no settings,
  // drivers, runtimes, network, first-run or game startup are requested.
  app.setAttribute('data-rebirth-health', 'ready')
  await deps.invoke(HEALTH_COMMAND, { protocol: HEALTH_PROTOCOL, proof: data.proof })
  return true
}
