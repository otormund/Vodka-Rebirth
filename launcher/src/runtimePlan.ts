import type { Hardware, Package } from './types'

export function vendor(gpu?: Hardware): 'nvidia' | 'amd' | 'intel' | 'unknown' {
  switch (gpu?.vendorId) {
    case 0x10de: return 'nvidia'
    case 0x1002: return 'amd'
    case 0x8086: return 'intel'
  }
  const name = gpu?.gpu ?? ''
  if (/nvidia|geforce|rtx|gtx/i.test(name)) return 'nvidia'
  if (/amd|radeon/i.test(name)) return 'amd'
  if (/intel|\barc\b/i.test(name)) return 'intel'
  return 'unknown'
}

// The provider describes which DLSS stack the selection needs, even before installation.
export function frameGenProvider(arch: string | undefined, int8: boolean, multiplier: string,
  generator = 'dlss'): 'native' | 'unlocker' | 'int8' | 'none' {
  if (!['default', 'dlss'].includes(generator) || !['2x', '3x', '4x'].includes(multiplier)) return 'none'
  switch (arch) {
    case 'blackwell': case 'rtx50': return 'native'
    case 'ada': case 'rtx40': return multiplier === '2x' ? 'native' : 'unlocker'
    case 'ampere': case 'rtx30':
    case 'turing': case 'rtx20': return int8 ? 'int8' : 'unlocker'
    default: return 'none'
  }
}

// Match dlss_fg_runtime. The INT8 proxy also supports upscaling, while the
// unlocker only loads for active DLSS frame generation.
export function launchHook(arch: string | undefined, int8: boolean, multiplier: string,
  generator = 'dlss'): 'unlocker' | 'int8' | 'none' {
  const provider = frameGenProvider(arch, int8, multiplier, generator)
  if (provider === 'unlocker' || provider === 'int8') return provider
  const xess = generator === 'xess' && ['2x', '3x', '4x'].includes(multiplier)
  if (xess || !['ampere', 'rtx30', 'turing', 'rtx20'].includes(arch ?? '')) return 'none'
  return int8 ? 'int8' : 'none'
}

export function warnNeuralRendering(neuralRendering: boolean, provider: ReturnType<typeof frameGenProvider>,
  multiplier: string, unlocker: boolean): boolean {
  if (!neuralRendering || provider !== 'unlocker') return false
  return unlocker || multiplier === '3x' || multiplier === '4x'
}

interface Selection {
  upscaler: string
  generator: string
  generation: string
  rr: string
}

// This is a package recommendation, not a prediction of successful SDK activation.
// Auto prefers DLSS on NVIDIA and FSR otherwise. An explicit incompatible DLSS
// request falls back to the game's own upscaler, not another vendor SDK.
export function recommendedUpscaler(value: string, gpu?: Hardware): string {
  const target = vendor(gpu)
  if (value === 'default') return target === 'nvidia' ? 'dlss' : 'fsr'
  if (value === 'dlss' && target !== 'nvidia' && target !== 'unknown') return 'off'
  return value
}
export function runtimePlan(packages: Package[], gpu: Hardware | undefined, selected: Selection, agility = true) {
  if (!agility) packages = packages.filter(pkg => pkg.id !== 'agility')
  const target = vendor(gpu)
  const rtx = target === 'nvidia'
  const automatic = rtx ? 'dlss' : 'fsr'
  const provider = (value: string) =>
    value === 'default' || (!rtx && value === 'dlss') ? automatic : value
  const up = recommendedUpscaler(selected.upscaler, gpu)
  const fg = provider(selected.generator)
  const wanted = new Set(agility ? ['agility', 'sdl'] : ['sdl'])
  if (up !== 'off') wanted.add(up)
  if (up === 'dlss' && selected.rr === 'on') wanted.add('dlss-rr')
  if (!['default', 'off'].includes(selected.generation)) {
    // Streamline includes the DLSS frame generator independently of the upscaler.
    wanted.add(fg === 'dlss' ? 'streamline' : fg)
  }
  const recommended = packages.filter(pkg => wanted.has(pkg.id))
  const optional = packages.filter(pkg => !wanted.has(pkg.id))
  const pending = recommended.filter(pkg => pkg.status !== 'Verified')
  return { recommended, optional, pending, verified: recommended.length - pending.length }
}
