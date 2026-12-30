import DefaultTheme from 'vitepress/theme'
import type { Theme } from 'vitepress'
import Download from './components/Download.vue'
import './custom.css'

export default {
  extends: DefaultTheme,
  enhanceApp({ app }) {
    app.component('Download', Download)
  },
} satisfies Theme
