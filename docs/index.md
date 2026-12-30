---
title: Kilocore Docs
titleTemplate: false
layout: false
search: false
head:
  - - meta
    - http-equiv: refresh
      content: 0; url=/guide/what-is-kilocore
  - - link
    - rel: canonical
      href: https://docs.kilomc.org/guide/what-is-kilocore
---

<script setup>
import { onMounted } from 'vue'
import { useRouter } from 'vitepress'

// The meta refresh only runs on a full page load, not when following a link to / inside the site.
const router = useRouter()
onMounted(() => router.go('/guide/what-is-kilocore'))
</script>
