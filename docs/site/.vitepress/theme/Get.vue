<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import {
  type Release,
  PLATFORMS,
  REPO,
  assetName,
  detectTarget,
  downloadUrl,
  fetchReleases,
  formatDate,
  formatSize,
  latestStable,
} from './releases'

const releases = ref<Release[]>([])
const tag = ref('')
const detected = ref<string | null>(null)
const failed = ref(false)

const latest = computed(() => latestStable(releases.value))
const release = computed(() => releases.value.find((r) => r.tag === tag.value))

// Links to the latest release work without the GitHub API, so the page is useful
// before the release data arrives, and when it never does.
const files = computed(() =>
  PLATFORMS.map((p) => {
    const asset = release.value?.assets.find((a) => a.name === assetName(p.target))
    return {
      ...p,
      file: assetName(p.target),
      url: release.value ? asset?.url : downloadUrl(p.target),
      size: asset ? formatSize(asset.size) : '',
      sha256: asset?.sha256 ?? '',
    }
  }).filter((f) => f.url),
)
const mine = computed(() => files.value.find((f) => f.target === detected.value))

onMounted(async () => {
  detected.value = await detectTarget()
  try {
    releases.value = await fetchReleases()
    tag.value = latest.value?.tag ?? ''
  } catch {
    failed.value = true
  }
})
</script>

<template>
  <section class="band get">
    <h1>Download Kilocore</h1>
    <p class="lead">One file, nothing else to install. Put it in an empty folder and run it.</p>
    <p v-if="mine" class="actions">
      <a class="button" :href="mine.url">Download for {{ mine.label }} {{ mine.arch }}</a>
      <span v-if="mine.size">{{ release?.tag }}, {{ mine.size }}</span>
    </p>
  </section>

  <section class="band sheet">
    <p v-if="release" class="version">
      <label for="version">Version</label>
      <select id="version" v-model="tag">
        <option v-for="r in releases" :key="r.tag" :value="r.tag">
          {{ r.tag }}{{ r.prerelease ? ' (pre-release)' : r.tag === latest?.tag ? ' (latest)' : '' }}
        </option>
      </select>
      <span>released {{ formatDate(release.published) }}</span>
      <a :href="release.notesUrl">Release notes</a>
    </p>
    <p v-else-if="failed" class="version">
      GitHub did not answer, so sizes and checksums are missing. These links still get the latest release.
      <a :href="`https://github.com/${REPO}/releases`">All releases</a>
    </p>
    <p v-else class="version">Latest release</p>

    <ul class="files">
      <li v-for="f in files" :key="f.target" :class="{ mine: f.target === detected }">
        <strong>{{ f.label }} <span>{{ f.arch }}</span></strong>
        <span>{{ f.size }}</span>
        <a class="button small" :href="f.url" :aria-label="`Download for ${f.label} ${f.arch}`">Download</a>
        <code v-if="f.sha256">SHA-256 {{ f.sha256 }}</code>
      </li>
    </ul>
    <p>Linux builds are static and run on any distribution.</p>
  </section>

  <section class="band dirt">
    <h2>First start</h2>
    <p>On Linux and macOS, make the file executable, then run it:</p>
    <pre tabindex="0"><code>chmod +x kilocore-*
./kilocore-*</code></pre>
    <p>On Windows, run the <code>.exe</code> from a terminal to see its messages. Then change what you like in <code>server.toml</code> and restart. <a href="https://docs.kilomc.org/guide/getting-started">Getting started</a> has the details.</p>
    <h2>Check the file</h2>
    <p>Compare the result with the SHA-256 above. <code>kilocore update</code> does this for you when it installs a new version.</p>
    <dl class="checks">
      <dt>Windows (PowerShell)</dt>
      <dd><pre tabindex="0"><code>(Get-FileHash .\kilocore-x86_64-pc-windows-msvc.exe).Hash.ToLower()</code></pre></dd>
      <dt>Linux</dt>
      <dd><pre tabindex="0"><code>sha256sum kilocore-*</code></pre></dd>
      <dt>macOS</dt>
      <dd><pre tabindex="0"><code>shasum -a 256 kilocore-*</code></pre></dd>
    </dl>
  </section>
</template>
