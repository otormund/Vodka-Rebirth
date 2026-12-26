import type { Language } from './types'

export const LAUNCHER_LANGUAGES: readonly [Language, string][] = [
  ['auto', 'Follow system language'],
  ['en', 'English'],
  ['ar', 'العربية'],
  ['zh-CN', '简体中文'],
  ['zh-TW', '繁體中文'],
  ['es', 'Español'],
  ['pt-BR', 'Português (Brasil)'],
  ['fr', 'Français'],
  ['de', 'Deutsch'],
  ['ru', 'Русский'],
  ['it', 'Italiano'],
  ['pl', 'Polski'],
  ['tr', 'Türkçe'],
  ['ja', '日本語'],
  ['ko', '한국어'],
  ['vi', 'Tiếng Việt'],
]

type Locale = Exclude<Language, 'auto'>
type Messages = Readonly<Record<string, string>>

// Load only the language the player needs.
const catalogs: Record<Locale, () => Promise<Messages>> = {
  en: async () => ({}),
  'ar': async () => (await import('./locales/ar')).default,
  'zh-CN': async () => (await import('./locales/zh-CN')).default,
  'zh-TW': async () => (await import('./locales/zh-TW')).default,
  'es': async () => (await import('./locales/es')).default,
  'pt-BR': async () => (await import('./locales/pt-BR')).default,
  'fr': async () => (await import('./locales/fr')).default,
  'de': async () => (await import('./locales/de')).default,
  'ru': async () => (await import('./locales/ru')).default,
  'it': async () => (await import('./locales/it')).default,
  'pl': async () => (await import('./locales/pl')).default,
  'tr': async () => (await import('./locales/tr')).default,
  'ja': async () => (await import('./locales/ja')).default,
  'ko': async () => (await import('./locales/ko')).default,
  'vi': async () => (await import('./locales/vi')).default,
}

let language: Locale = 'en'
let messages: Messages = {}
let request = 0

export function systemLocale(tags: readonly string[]): Locale {
  for (const tag of tags) {
    try {
      const locale = new Intl.Locale(tag.replaceAll('_', '-'))
      const code = locale.language
      if (code === 'zh') return locale.maximize().script === 'Hant' ? 'zh-TW' : 'zh-CN'
      if (code === 'pt') return 'pt-BR'
      if (Object.hasOwn(catalogs, code)) return code as Locale
    } catch {
      // Ignore malformed OS language tags.
    }
  }
  return 'en'
}

/** Keep the saved preference separate from the language currently displayed. */
export async function setLanguage(value: string, system: string | null): Promise<Language | null> {
  const serial = ++request
  const preference = Object.hasOwn(catalogs, value) ? value as Locale : 'auto'
  const next = preference === 'auto' ? systemLocale(system ? [system] : navigator.languages) : preference
  const table = await catalogs[next]()
  if (serial !== request) return null
  messages = table
  language = next
  document.documentElement.lang = next
  document.documentElement.dir = next === 'ar' ? 'rtl' : 'ltr'
  return preference
}

export function getLanguage(): Locale {
  return language
}

/** Joins short facts in one line, such as a date and a slot count. */
export function listSeparator(): string {
  const language = getLanguage()
  return language === 'ar' ? '، ' : /^(zh|ja)/.test(language) ? '、' : ', '
}

// These are known current-product display templates, not a global text rewrite.
// Keep legacy message IDs for translations and IPC compatibility. Historic
// upstream releases, attribution, migration labels, paths, and arbitrary log
// text are intentionally outside this list. Brand BEFORE formatting arguments.
const currentProductMessages = new Set([
  " Your previous VODKA saves were kept in {0}.",
  "{0} reports DXR tier {1} to VODKA. Its lighting needs tier 1.1.",
  "{0} reports no DXR support to VODKA. Its lighting needs tier 1.1.",
  "{0} running: it can swap triggers and bumpers or send each button twice. Close it while playing (VODKA reads Xbox, PlayStation and most pads directly).",
  "{0}. VODKA is tuned and tested on NVIDIA only; AMD cards often crash in the shader compiler. LarpCity has a separate AMD build.",
  "{0}. VODKA is tuned and tested on NVIDIA only.",
  "About {0} GB, estimated from the files the driver opened for VODKA. A very large cache makes starting the game slower. To clear the cache of all games, set Shader Cache Size to Off in the NVIDIA app under Graphics, restart Windows and follow NVIDIA's guide \"Deleting NVIDIA Shader Cache files\".",
  "An earlier VODKA change is still in place. Restore it first.",
  "Balanced requires a newer VODKA core. Update or choose Fast or Full.",
  "Bring your story saves over. Your current VODKA saves are backed up first, never deleted.",
  "Changes the language of the VODKA launcher interface.",
  "Check for a VODKA update and try again.",
  "Check the game folder and VODKA core in Settings → Launcher → Folders.",
  "Check the VODKA core in Settings → Launcher → Folders first.",
  "Check the VODKA core in Settings → Launcher → Folders.",
  "Choose a folder outside the VODKA source tree",
  "Choose a save folder separate from the current VODKA saves.",
  "Choose the game, VODKA and data folders in Settings first.",
  "Choose the VODKA core from your installation.",
  "Choose the VODKA core in Settings → Launcher → Folders first.",
  "Clean ({0} VODKA shader files, no foreign shader packs).",
  "Close VODKA completely, start it again and press Recheck all.",
  "Copy diagnostics and paste them in the VODKA community. Personal paths are removed.",
  "Could not determine VODKA install directory",
  "Download the compiler from Microsoft, verify both checksums and install it beside the VODKA core?",
  "Downloaded release archive contained no VODKA files",
  "Downloading VODKA v{0}…",
  "Extract the complete VODKA release again to restore the bundled shaders, then switch to them.",
  "Found {0} unrecognized extra file(s) in shader-replace. Clean them so only VODKA's shipped shaders remain.",
  "How many shaders VODKA compiles before the game starts. Full prevents the most stutter. Fast starts sooner but stutters more.",
  "Incompatible lighting-tile shaders: pre-v0.9.0 shaders use an 8-bit tile layout. This v0.9.0+ vodka.exe uses a 9-bit wide-tile layout. Mixing them causes horizontal shadow striping and broken lighting. Restore vodka.exe and shader-replace/ together from the same complete VODKA release.",
  "Incomplete bundled shader pack ({0} missing) in {1}. Restore the matching pack or select the new vodka.exe in Settings → Launcher → Folders → VODKA core. Missing files: {2}",
  "Install VODKA v{0}?",
  "Installing VODKA v{0}…",
  "Join Fluxer",
  "No drive has enough free space for VODKA to add a pagefile safely (about 30 GB). Free up space and press Recheck all, or set it by hand:",
  "None running. If buttons still feel swapped, turn off Steam Input for VODKA (when added to Steam) and the controller's own remap app (e.g. SCUF).",
  "NVIDIA shader cache for VODKA",
  "On (set by VODKA)",
  "Path to the VODKA core",
  "Restart VODKA and press Recheck all.",
  "Select a VODKA core (vodka.exe) from a VODKA release first.",
  "Select the VODKA executable (vodka.exe)",
  "Set up <b>VODKA</b>",
  "Set up in a way VODKA does not change automatically. Check it in the Windows Virtual memory settings.",
  "Set up VODKA",
  "Shortcut \"VODKA\" created on the desktop",
  "Shortcut \"VODKA\" updated on the desktop",
  "Stop the current VODKA operation before installing runtimes",
  "Stop VODKA before installing an update",
  "Stop VODKA before installing an update.",
  "That is the launcher itself. Check the VODKA core in Settings → Launcher → Folders.",
  "The bundled shaders are not complete. Extract the complete VODKA release again.",
  "The environment variable LARP_SHADER_REPLACE selects it. Remove the variable and restart VODKA to use the bundled shaders.",
  "The environment variable LARP_SHADER_REPLACE selects the shader folder {0}. Remove the variable and restart VODKA to use the bundled shaders.",
  "The selected vodka.exe is from an older release that does not support --console. Choose the bundled vodka.exe in Settings → Launcher → Folders → VODKA core.",
  "The setting selects it, and the environment variable LARP_SHADER_REPLACE selects another folder. Clear the setting, remove the variable and restart VODKA to use the bundled shaders.",
  "The setting was changed outside VODKA, so nothing was changed. Check it by hand.",
  "The shader-replace folder has no VODKA shader files. Extract shader-replace again from the complete release archive.",
  "The VODKA executable needs a parent directory",
  "There is no VODKA DXR change to restore. Recheck to refresh.",
  "There is no VODKA pagefile change to restore. Recheck to refresh.",
  "This is VODKA’s bundled shader folder, already used when the setting is blank. The setting stays blank.",
  "This puts back the exact pagefile settings VODKA saved before its change.",
  "This replaces VODKA and its launcher. Your game and saves stay in place. Older versions may ignore newer settings.",
  "Turned off in VODKA's launch settings, so lighting is simplified.",
  "Two steps: point VODKA at the game and at vodka.exe. Everything else is set up for you.",
  "Updated to v{0} — restarting VODKA…",
  "Version",
  "VODKA",
  "VODKA {0} is available",
  "VODKA backs up your saves before every import or update.",
  "VODKA cannot write to the folder {0}.",
  "VODKA changes one NVIDIA driver setting, for {0} only. Other games and your global NVIDIA settings stay as they are.",
  "VODKA core",
  "VODKA core found",
  "VODKA could not initialize Direct3D 12 ({0}). See launcher.log for details.",
  "VODKA could not read the executable image.",
  "VODKA could not recognize this game build.",
  "VODKA could not resolve the import {0} (0xC0000409). See launcher.log for details.",
  "VODKA finds most things on its own.",
  "VODKA now uses its bundled shaders. The old folder was kept.",
  "VODKA only changes this itself when vodka.exe has an NVIDIA profile of its own. To change it by hand:",
  "VODKA requires Direct3D 12 enhanced barriers, which are unavailable on the selected GPU (0x887A0004).",
  "VODKA stopped on an internal error.",
  "VODKA update",
  "VODKA v{0} · Quick settings save automatically and apply when the game starts.",
  "VODKA v{0} is available",
  "VODKA v{0} is available — click to install",
  "VODKA v{0} is up to date.",
  "VODKA version",
  "VODKA will verify the download against the SHA-256 checksum from {0}.",
  "Writes VODKA’s recommended shader settings to the NVIDIA driver. Windows asks for administrator approval.",
])
const productName = (text: string): string => text.replace(/\b(?:VODKA|Vodka)\b(?! Rebirth)/g, 'Vodka Rebirth')
const currentProductAliases = new Map([...currentProductMessages].map(key => [productName(key), key]))

export function messageCatalogKey(source: string): string {
  return currentProductAliases.get(source) ?? source
}

export function isCurrentProductMessage(source: string): boolean {
  return currentProductMessages.has(messageCatalogKey(source))
}
export function t(source: string, ...args: (string | number)[]): string {
  const key = messageCatalogKey(source)
  const translated = Object.hasOwn(messages, source) ? messages[source] : Object.hasOwn(messages, key) ? messages[key] : source
  const text = isCurrentProductMessage(key) ? productName(translated) : translated
  if (!args.length) return text
  // Keep the two operands together in an RTL sentence. The inner isolates
  // still protect each operand (including Arabic digits and localized units).
  const template = language === 'ar'
    ? text.replace(/\{\d+\}\s*[/-]\s*\{\d+\}/g, '\u2066$&\u2069')
    : text
  const formatted = template.replace(/\{(\d+)\}/g, (key, index) => {
    const value = args[Number(index)]
    if (value == null) return key
    // Keep paths, hardware names and dimensions readable inside Arabic sentences.
    return language === 'ar' && value !== '' ? '\u2068' + value + '\u2069' : String(value)
  })
  // Runtime downloads also join two separately formatted sizes with a slash.
  // Keep each value with its unit and the separator between two LTR runs.
  if (language === 'ar' && /^\{0\} (?:[KMG]i?)?B$/.test(source)) return '\u200e\u2066' + formatted + '\u2069\u200e'
  return formatted
}
