<script setup lang="ts">
import { onMounted, ref } from 'vue'
import Chunk from './Chunk.vue'
import { detectTarget, downloadUrl } from './releases'

const steps = {
  Windows: [
    `Invoke-WebRequest -OutFile kilocore.exe ${downloadUrl('x86_64-pc-windows-msvc')}`,
    '.\\kilocore.exe',
  ],
  Linux: [
    `curl -fLo kilocore ${downloadUrl('x86_64-unknown-linux-musl')}`,
    'chmod +x kilocore',
    './kilocore',
  ],
  macOS: [
    `curl -fLo kilocore ${downloadUrl('aarch64-apple-darwin')}`,
    'chmod +x kilocore',
    './kilocore',
  ],
}
type Os = keyof typeof steps
const names = Object.keys(steps) as Os[]
const os = ref<Os>('Linux')
const copied = ref(false)

onMounted(async () => {
  const target = await detectTarget()
  if (target?.includes('windows')) os.value = 'Windows'
  if (target?.includes('apple')) os.value = 'macOS'
})

async function copy() {
  await navigator.clipboard.writeText(steps[os.value].join('\n'))
  copied.value = true
  setTimeout(() => (copied.value = false), 2000)
}

const figures = [
  ['6 MiB', 'of memory when idle'],
  ['22 ms', 'from launch to the first reply'],
  ['50,000', 'pings a second on one core'],
]
const features = [
  ['Real logins', 'Accounts are checked with Mojang, and connections are encrypted and compressed.'],
  ['One shared chunk', 'The flat world is built and compressed once, then sent to every player. A longer view costs no extra memory.'],
  ['Your server list entry', 'Color codes, hex colors and gradients in the message, plus your own icon.'],
  ['Updates that ask first', 'The server tells you when a release is out. One command checks its SHA-256 and installs it.'],
]
const milestones = [
  ['Server list', 'done'],
  ['Login', 'done'],
  ['Flat world', 'done'],
  ['Many players', 'next'],
  ['Saved worlds', 'later'],
]
</script>

<template>
  <section class="band hero">
    <div>
      <h1>A Minecraft server that weighs almost nothing</h1>
      <p class="lead">Kilocore is a Java Edition server written from scratch in Rust. One small file, no Java to install.</p>
      <p class="actions">
        <a class="button" href="/get/">Download</a>
        <a class="button plain" href="https://docs.kilomc.org/guide/getting-started">Get started</a>
      </p>
      <p class="note">Early days: players on 26.1 to 26.3 can join and walk a flat world. They do not see each other yet, and nothing is saved.</p>
    </div>
    <Chunk />
  </section>

  <section class="band grass">
    <dl class="figures">
      <div v-for="[value, label] in figures" :key="label">
        <dt>{{ label }}</dt>
        <dd>{{ value }}</dd>
      </div>
    </dl>
    <p>Measured on Windows 11 with the server held to one performance core. <a href="https://docs.kilomc.org/guide/performance">See how, and run it yourself</a>.</p>
  </section>

  <section class="band dirt">
    <div class="start">
      <div>
        <h2>Running in a minute</h2>
        <p>Download it and start it. The first start writes a <code>server.toml</code> with every setting explained, and the server listens on port 25565.</p>
      </div>
      <div class="terminal">
        <div class="tabs">
          <button v-for="n in names" :key="n" type="button" :aria-pressed="os === n" @click="os = n">{{ n }}</button>
          <button type="button" class="copy" @click="copy">{{ copied ? 'Copied' : 'Copy' }}</button>
        </div>
        <pre tabindex="0"><code>{{ steps[os].join('\n') }}</code></pre>
      </div>
    </div>
    <ul class="features">
      <li v-for="[title, text] in features" :key="title">
        <h3>{{ title }}</h3>
        <p>{{ text }}</p>
      </li>
    </ul>
  </section>

  <section class="band deep">
    <h2>Built one layer at a time</h2>
    <ol class="milestones">
      <li v-for="[name, state] in milestones" :key="name" :class="state">
        <strong>{{ name }}</strong>
        <span>{{ { done: 'Done', next: 'Next', later: 'Later' }[state] }}</span>
      </li>
    </ol>
    <p><a href="https://docs.kilomc.org/guide/milestones">What each milestone covers</a></p>
  </section>
</template>
