import type { Theme } from 'vitepress'
import '@fontsource/pixelify-sans/latin-400.css'
import '@fontsource/pixelify-sans/latin-600.css'
import './style.css'
import Get from './Get.vue'
import Home from './Home.vue'
import Layout from './Layout.vue'

export default {
  Layout,
  enhanceApp({ app }) {
    app.component('Home', Home)
    app.component('Get', Get)
  },
} satisfies Theme
