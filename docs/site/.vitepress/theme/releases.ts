// Release data from the GitHub REST API, fetched in the browser.
// Unauthenticated requests are limited to 60 an hour per IP, so results are
// cached in sessionStorage for a few minutes.

export const REPO = 'pyrogenous/kilocore'

export interface Asset {
  name: string
  size: number
  url: string
  sha256: string | null
  downloads: number
}

export interface Release {
  tag: string
  name: string
  published: string
  prerelease: boolean
  notesUrl: string
  body: string
  assets: Asset[]
}

export interface Platform {
  target: string
  os: 'linux' | 'macos' | 'windows'
  label: string
  arch: string
}

export const PLATFORMS: Platform[] = [
  { target: 'x86_64-pc-windows-msvc', os: 'windows', label: 'Windows', arch: 'x64' },
  { target: 'x86_64-unknown-linux-musl', os: 'linux', label: 'Linux', arch: 'x86_64' },
  { target: 'aarch64-unknown-linux-musl', os: 'linux', label: 'Linux', arch: 'ARM64' },
  { target: 'aarch64-apple-darwin', os: 'macos', label: 'macOS', arch: 'Apple silicon' },
  { target: 'x86_64-apple-darwin', os: 'macos', label: 'macOS', arch: 'Intel' },
]

const CACHE_KEY = 'kilocore:releases'
const CACHE_MS = 10 * 60 * 1000

function toRelease(r: any): Release {
  return {
    tag: r.tag_name,
    name: r.name || r.tag_name,
    published: r.published_at,
    prerelease: r.prerelease,
    notesUrl: r.html_url,
    body: r.body || '',
    assets: (r.assets || [])
      .filter((a: any) => !a.name.endsWith('.sha256'))
      .map((a: any) => ({
        name: a.name,
        size: a.size,
        url: a.browser_download_url,
        // GitHub computes a digest for every uploaded asset.
        sha256: typeof a.digest === 'string' && a.digest.startsWith('sha256:') ? a.digest.slice(7) : null,
        downloads: a.download_count,
      })),
  }
}

export async function fetchReleases(): Promise<Release[]> {
  try {
    const cached = JSON.parse(sessionStorage.getItem(CACHE_KEY) || 'null')
    if (cached && Date.now() - cached.at < CACHE_MS) return cached.releases
  } catch {}

  const res = await fetch(`https://api.github.com/repos/${REPO}/releases?per_page=20`, {
    headers: { Accept: 'application/vnd.github+json' },
  })
  if (!res.ok) {
    throw new Error(res.status === 403 ? 'GitHub API rate limit reached, try again later.' : `GitHub API returned ${res.status}.`)
  }
  const releases = ((await res.json()) as any[]).filter((r) => !r.draft).map(toRelease)
  try {
    sessionStorage.setItem(CACHE_KEY, JSON.stringify({ at: Date.now(), releases }))
  } catch {}
  return releases
}

export function latestStable(releases: Release[]): Release | undefined {
  return releases.find((r) => !r.prerelease) ?? releases[0]
}

export function assetName(target: string): string {
  return `kilocore-${target}${target.includes('windows') ? '.exe' : ''}`
}

/** Always the latest stable release, without asking the API. */
export function downloadUrl(target: string): string {
  return `https://github.com/${REPO}/releases/latest/download/${assetName(target)}`
}

// Best guess at the visitor's platform. Apple silicon Macs report "Intel" in
// the user agent, so macOS defaults to aarch64.
export async function detectTarget(): Promise<string | null> {
  const nav: any = navigator
  const ua = navigator.userAgent.toLowerCase()
  let arch = ''
  try {
    if (nav.userAgentData?.getHighEntropyValues) {
      const v = await nav.userAgentData.getHighEntropyValues(['architecture'])
      arch = (v.architecture || '').toLowerCase()
    }
  } catch {}
  if (ua.includes('windows')) return 'x86_64-pc-windows-msvc'
  if (ua.includes('mac os') || ua.includes('macintosh')) {
    return arch === 'x86' ? 'x86_64-apple-darwin' : 'aarch64-apple-darwin'
  }
  if (ua.includes('android') || ua.includes('iphone') || ua.includes('ipad')) return null
  if (ua.includes('linux')) {
    return arch === 'arm' || ua.includes('aarch64') ? 'aarch64-unknown-linux-musl' : 'x86_64-unknown-linux-musl'
  }
  return null
}

export function formatSize(bytes: number): string {
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KiB`
  return `${(bytes / 1024 / 1024).toFixed(1)} MiB`
}

export function formatDate(iso: string): string {
  return new Date(iso).toLocaleDateString(undefined, { year: 'numeric', month: 'short', day: 'numeric' })
}
