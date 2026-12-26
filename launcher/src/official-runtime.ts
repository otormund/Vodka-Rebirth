/** The audited manual offer list mirrors the native allowlist. It is not an
 * authorization for automatic/bulk downloads or for arbitrary source URLs.
 * Vendor product names and exact version numbers are not localized. */
export function officialRuntimeOffer(id: string): { product: string; sizeMB: number; links: [string, string][] } | undefined {
  switch (id) {
    case 'agility': return { product: 'Direct3D 12 Agility SDK 1.620.2', sizeMB: 33,
      links: [['agility-license', 'Microsoft Direct3D 12 Agility SDK']] }
    case 'sdl': return { product: 'SDL3 3.4.20', sizeMB: 1.1,
      links: [['sdl-license', 'SDL3']] }
    case 'dlss': return { product: 'NVIDIA DLSS Super Resolution 310.9.16', sizeMB: 59,
      links: [['dlss-license', 'NVIDIA RTX SDKs']] }
    case 'dlss-rr': return { product: 'NVIDIA DLSS Ray Reconstruction 310.9.16', sizeMB: 46,
      links: [['dlss-license', 'NVIDIA RTX SDKs']] }
    case 'fsr': return { product: 'AMD FidelityFX 2.4.0', sizeMB: 83,
      links: [['fsr-license', 'AMD FidelityFX SDK']] }
    case 'xess': return { product: 'Intel XeSS 3.0.2', sizeMB: 73,
      links: [['xess-license', 'Intel XeSS SDK']] }
    case 'streamline': return { product: 'NVIDIA Streamline 2.14.16', sizeMB: 263,
      links: [['streamline-license', 'NVIDIA Streamline'], ['dlss-license', 'NVIDIA RTX SDKs'],
        ['streamline-release', 'NVIDIA Streamline']] }
    default: return undefined
  }
}
