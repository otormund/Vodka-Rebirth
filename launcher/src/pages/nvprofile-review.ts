import { t } from '../i18n'
import { esc } from '../ui'

export interface NvProfilePreview {
  token: string
  app: string
  exe: string
  profile: string
  applications: number
  predefined: boolean
  action: 'existingApplication' | 'addApplication' | 'createProfile'
  association: string | null
  previous: number | null
  value: number
  needsChange: boolean
}

export interface NvProfileOutcome {
  status: 'applied' | 'alreadySet' | 'stale' | 'administratorRequired' | 'failed' | 'verifyUnknown'
  code: number | null
  step: string | null
}

const hex = (value: number): string => '0x' + value.toString(16).toUpperCase().padStart(8, '0')

export function nvProfileBody(preview: NvProfilePreview): string {
  const action = preview.action === 'createProfile'
    ? 'Create the original larp profile and add vodka.exe.'
    : preview.action === 'addApplication'
      ? 'Add vodka.exe to the existing larp profile.'
      : 'Update the existing application profile without reassigning it.'
  const old = preview.previous === null ? t('Not present (treated as 0)') : hex(preview.previous)
  return [
    '<p>' + esc(t(action)) + '</p>',
    '<dl class="system-hardware">',
    '<div><dt>' + esc(t('Core')) + '</dt><dd><bdi dir="ltr">' + esc(preview.exe) + '</bdi></dd></div>',
    '<div><dt>' + esc(t('Profile')) + '</dt><dd><bdi>' + esc(preview.profile) + '</bdi></dd></div>',
    '<div><dt>' + esc(t('Application')) + '</dt><dd><bdi>' + esc(preview.association ?? preview.app) + '</bdi></dd></div>',
    '<div><dt>' + esc(t('Applications already in this profile')) + '</dt><dd>' + esc(String(preview.applications)) + '</dd></div>',
    '<div><dt>' + esc(t('Driver predefined profile')) + '</dt><dd>' + esc(t(preview.predefined ? 'Yes' : 'No')) + '</dd></div>',
    '<div><dt>' + esc(t('Setting 0x001ABC0F before')) + '</dt><dd><bdi dir="ltr">' + esc(old) + '</bdi></dd></div>',
    '<div><dt>' + esc(t('Setting 0x001ABC0F after')) + '</dt><dd><bdi dir="ltr">' + esc(hex(preview.value)) + '</bdi></dd></div>',
    '</dl>',
    '<p>' + esc(t('This is a persistent NVIDIA driver-profile change. Other VODKA forks with the same vodka.exe name, or applications sharing this profile, may also be affected. Only the original shader-heap bit is added; other bits are preserved.')) + '</p>',
    '<p>' + esc(t('Apply only if you accept this shared profile risk. The launcher will recheck the reviewed profile before changing it.')) + '</p>',
  ].join('')
}

export function nvProfileOutcome(result: NvProfileOutcome): { text: string; error: boolean } {
  switch (result.status) {
    case 'applied':
      return {text:t('NVIDIA shader heap profile applied and verified. It applies on the next game start.'),error:false}
    case 'alreadySet':
      return {text:t('The NVIDIA shader heap profile is already set. No change was needed.'),error:false}
    case 'stale':
      return {text:t('Something changed since the preview, so nothing was changed. Review it again.'),error:true}
    case 'administratorRequired':
      return {text:t('NVIDIA requires administrator rights. No successful change was confirmed. Close the launcher, reopen it as administrator to review and retry, then reopen normally before playing.'),error:true}
    case 'verifyUnknown':
      return {text:t('The NVIDIA driver change could not be confirmed. Review the current profile before retrying.'),error:true}
    default:
      return {text:t('NVIDIA profile change failed ({0}, {1}). No successful change was confirmed.',result.step ?? '?',result.code ?? '?'),error:true}
  }
}