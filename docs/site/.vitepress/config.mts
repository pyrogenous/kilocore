// kilomc.org: the home page and /get/. The documentation (docs.kilomc.org) is the
// VitePress site one folder up; both share its public folder and packages.
import { mkdirSync, readdirSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { defineConfig } from 'vitepress'

const docs = fileURLToPath(new URL('../..', import.meta.url))
const HOME = 'https://kilomc.org'
const DOCS = 'https://docs.kilomc.org'

/** A page that forwards to `url`, keeping the #section. */
const redirect = (url: string) => `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Moved</title>
<link rel="canonical" href="${url}">
<script>location.replace(${JSON.stringify(url)} + location.hash)</script>
<meta http-equiv="refresh" content="0; url=${url}">
</head>
<body><p>This page is now at <a href="${url}">${url}</a>.</p></body>
</html>
`

export default defineConfig({
  lang: 'en-US',
  title: 'Kilocore',
  appearance: false,
  sitemap: { hostname: HOME },
  vite: { publicDir: join(docs, 'public') },
  head: [
    ['link', { rel: 'icon', type: 'image/webp', href: '/logo.webp' }],
    ['meta', { name: 'theme-color', content: '#8fd3f7' }],
    ['meta', { property: 'og:site_name', content: 'Kilocore' }],
    ['meta', { property: 'og:type', content: 'website' }],
  ],
  transformHead({ pageData }) {
    const url = `${HOME}/${pageData.relativePath.replace(/index\.md$/, '')}`
    return [
      ['link', { rel: 'canonical', href: url }],
      ['meta', { property: 'og:url', content: url }],
      ['meta', { property: 'og:title', content: pageData.title }],
      ['meta', { property: 'og:description', content: pageData.description }],
    ]
  },
  // The documentation used to be served from kilomc.org: keep its old links working.
  buildEnd({ outDir }) {
    const write = (path: string, url: string) => {
      const file = join(outDir, path)
      mkdirSync(dirname(file), { recursive: true })
      writeFileSync(file, redirect(url))
    }
    write('download.html', `${HOME}/get/`)
    for (const file of readdirSync(join(docs, 'guide'))) {
      if (!file.endsWith('.md')) continue
      const page = file.slice(0, -3)
      write(`guide/${page}.html`, `${DOCS}/guide/${page}`)
    }
  },
})
