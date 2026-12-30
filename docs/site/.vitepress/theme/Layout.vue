<script setup lang="ts">
import { useData } from 'vitepress'

const { page } = useData()
</script>

<template>
  <a class="skip" href="#main">Skip to content</a>
  <header class="band">
    <a class="brand" href="/"><img src="/logo.webp" alt="" width="36" height="36" />Kilocore</a>
    <nav aria-label="Main">
      <a href="/get/">Download</a>
      <a href="https://docs.kilomc.org/">Docs</a>
      <a href="https://github.com/pyrogenous/kilocore">GitHub</a>
      <a href="https://discord.gg/egHV9D7Ukc">Discord</a>
    </nav>
  </header>
  <main id="main">
    <section v-if="page.isNotFound" class="band lost">
      <h1>There is no block here</h1>
      <p>This page does not exist. Go back to the <a href="/">home page</a> or read the <a href="https://docs.kilomc.org/">docs</a>.</p>
    </section>
    <Content v-else />
  </main>
  <footer class="band bedrock">
    <p>Kilocore is open source under the <a href="https://github.com/pyrogenous/kilocore/blob/master/LICENSE">MIT License</a>.</p>
    <p>Not an official Minecraft product. Not approved by or associated with Mojang or Microsoft.</p>
  </footer>
</template>
