import { defineConfig } from 'vitepress'

// docs.kilomc.org. The home page and downloads (kilomc.org) live in pyrogenous/www-kilomc.
export default defineConfig({
  srcExclude: ['site/**'],
  sitemap: {
    hostname: 'https://docs.kilomc.org',
    // The home and download pages only redirect
    transformItems: (items) => items.filter(({ url }) => url.startsWith('guide/')),
  },
  lang: 'en-US',
  title: 'Kilocore Docs',
  description: 'A Minecraft: Java Edition server written from scratch in Rust, built to use as little CPU and memory as possible.',
  cleanUrls: true,
  lastUpdated: true,
  head: [
    ['link', { rel: 'icon', sizes: '32x32', href: '/favicon.ico' }],
    ['link', { rel: 'icon', type: 'image/svg+xml', href: '/favicon.svg' }],
    ['meta', { name: 'theme-color', content: '#0a0a0a' }],
  ],
  transformHead({ pageData, title, description }) {
    // The other pages only redirect and set their own canonical address
    if (!pageData.relativePath.startsWith('guide/')) return
    const home = 'https://kilomc.org/'
    const docs = 'https://docs.kilomc.org/'
    const url = docs + pageData.relativePath.replace(/\.md$/, '')
    const crumb = (position: number, name: string, item: string) => ({ '@type': 'ListItem', position, name, item })
    const breadcrumbs = {
      '@context': 'https://schema.org',
      '@type': 'BreadcrumbList',
      itemListElement: [crumb(1, 'Kilocore', home), crumb(2, 'Docs', docs), crumb(3, pageData.title, url)],
    }
    return [
      ['link', { rel: 'canonical', href: url }],
      ['meta', { property: 'og:type', content: 'article' }],
      ['meta', { property: 'og:site_name', content: 'Kilocore Docs' }],
      ['meta', { property: 'og:title', content: title }],
      ['meta', { property: 'og:description', content: description }],
      ['meta', { property: 'og:url', content: url }],
      ['meta', { property: 'og:image', content: home + 'og.png' }],
      ['meta', { name: 'twitter:card', content: 'summary_large_image' }],
      ['script', { type: 'application/ld+json' }, JSON.stringify(breadcrumbs)],
    ]
  },
  themeConfig: {
    logo: { light: '/kilo-light.svg', dark: '/kilo-dark.svg', alt: 'KILO docs' },
    siteTitle: false,
    logoLink: '/guide/what-is-kilocore',
    nav: [
      { text: 'Home', link: 'https://kilomc.org/', target: '_self' },
      { text: 'Download', link: 'https://kilomc.org/get/', target: '_self' },
      { text: 'Contribute', link: 'https://kilomc.org/contribute', target: '_self' },
    ],
    sidebar: [
      {
        text: 'Introduction',
        items: [
          { text: 'What is Kilocore?', link: '/guide/what-is-kilocore' },
          { text: 'Getting started', link: '/guide/getting-started' },
        ],
      },
      {
        text: 'Administration',
        items: [
          { text: 'Configuration', link: '/guide/configuration' },
          { text: 'MOTD and icon', link: '/guide/motd' },
          { text: 'Players and login', link: '/guide/login' },
          { text: 'Features', link: '/guide/features' },
          { text: 'The world', link: '/guide/world' },
          { text: 'Structures', link: '/guide/structures' },
          { text: 'Import a world', link: '/guide/import' },
          { text: 'Chat and commands', link: '/guide/chat' },
          { text: 'Server console', link: '/guide/console' },
          { text: 'Hosting', link: '/guide/hosting' },
          { text: 'Updates', link: '/guide/updates' },
          { text: 'Troubleshooting', link: '/guide/troubleshooting' },
        ],
      },
      {
        text: 'Project',
        items: [
          { text: 'Milestones', link: '/guide/milestones' },
          { text: 'The story so far', link: '/guide/history' },
          { text: 'Performance', link: '/guide/performance' },
          { text: 'How it works', link: '/guide/how-it-works' },
          { text: 'Contributing', link: '/guide/contributing' },
          { text: 'Developer tools', link: '/guide/tools' },
          { text: 'Releasing', link: '/guide/releasing' },
        ],
      },
    ],
    socialLinks: [
      { icon: 'github', link: 'https://github.com/pyrogenous/kilocore' },
      { icon: 'discord', link: 'https://discord.gg/egHV9D7Ukc' },
    ],
    editLink: {
      pattern: 'https://github.com/pyrogenous/kilocore/edit/master/docs/:path',
      text: 'Edit this page on GitHub',
    },
    search: { provider: 'local' },
    footer: {
      message: 'Released under the MIT License.',
      copyright: 'Copyright © 2026 pyrogenous',
    },
  },
})
