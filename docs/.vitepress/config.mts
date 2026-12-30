import { defineConfig } from 'vitepress'

// GitHub Pages serves a project site under /<repo>/; with a custom domain it is /.
// The deploy workflow passes the right value from actions/configure-pages.
const base = process.env.DOCS_BASE ? process.env.DOCS_BASE.replace(/\/?$/, '/') : '/'

export default defineConfig({
  base,
  lang: 'en-US',
  title: 'Kilocore',
  description: 'A Minecraft: Java Edition server written from scratch in Rust, built to use as little CPU and memory as possible.',
  cleanUrls: true,
  lastUpdated: true,
  head: [
    ['link', { rel: 'icon', type: 'image/webp', href: `${base}logo.webp` }],
    ['meta', { name: 'theme-color', content: '#0ca678' }],
  ],
  themeConfig: {
    logo: '/logo.webp',
    nav: [
      { text: 'Guide', link: '/guide/getting-started' },
      { text: 'Milestones', link: '/guide/milestones' },
      { text: 'Download', link: 'https://github.com/pyrogenous/kilocore/releases/latest' },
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
        text: 'Running a server',
        items: [
          { text: 'Configuration', link: '/guide/configuration' },
          { text: 'MOTD and icon', link: '/guide/motd' },
          { text: 'Login and online mode', link: '/guide/login' },
          { text: 'Updates', link: '/guide/updates' },
        ],
      },
      {
        text: 'Project',
        items: [
          { text: 'Performance', link: '/guide/performance' },
          { text: 'Milestones', link: '/guide/milestones' },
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
