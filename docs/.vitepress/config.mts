import { defineConfig } from 'vitepress'

// docs.kilomc.org. The home page and downloads (kilomc.org) are the separate site in site/.
export default defineConfig({
  srcExclude: ['site/**'],
  sitemap: { hostname: 'https://docs.kilomc.org' },
  lang: 'en-US',
  title: 'Documentation',
  description: 'A Minecraft: Java Edition server written from scratch in Rust, built to use as little CPU and memory as possible.',
  cleanUrls: true,
  lastUpdated: true,
  head: [
    ['link', { rel: 'icon', sizes: '32x32', href: '/favicon.ico' }],
    ['link', { rel: 'icon', type: 'image/svg+xml', href: '/favicon.svg' }],
    ['meta', { name: 'theme-color', content: '#0a0a0a' }],
  ],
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
          { text: 'The world', link: '/guide/world' },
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
