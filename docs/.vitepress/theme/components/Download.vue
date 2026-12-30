<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { VPButton } from 'vitepress/theme'
import {
  type Asset,
  type Release,
  PLATFORMS,
  detectTarget,
  fetchReleases,
  formatDate,
  formatSize,
  latestStable,
  platformOf,
} from '../releases'

const releases = ref<Release[]>([])
const selectedTag = ref('')
const detected = ref<string | null>(null)
const loading = ref(true)
const error = ref<string | null>(null)

const latest = computed(() => latestStable(releases.value))
const release = computed(() => releases.value.find((r) => r.tag === selectedTag.value))

// Assets in platform order, unknown ones last.
const assets = computed(() => {
  const order = (a: Asset) => {
    const i = PLATFORMS.findIndex((p) => a.name.includes(p.target))
    return i < 0 ? PLATFORMS.length : i
  }
  return [...(release.value?.assets ?? [])].sort((a, b) => order(a) - order(b))
})

const recommended = computed(() => detected.value && assets.value.find((a) => a.name.includes(detected.value!)))

function label(a: Asset) {
  const p = platformOf(a)
  return p ? `${p.label} ${p.arch}` : a.name
}

async function load() {
  loading.value = true
  error.value = null
  try {
    releases.value = await fetchReleases()
    selectedTag.value = latest.value?.tag ?? ''
    if (!releases.value.length) error.value = 'No releases have been published yet.'
  } catch (e: any) {
    error.value = e?.message || 'Could not load releases.'
  } finally {
    loading.value = false
  }
}

onMounted(async () => {
  detected.value = await detectTarget()
  load()
})
</script>

<template>
  <div class="kc-download">
    <p v-if="loading">Loading releases&hellip;</p>

    <div v-else-if="error" class="danger custom-block">
      <p class="custom-block-title">Could not load releases</p>
      <p>{{ error }} <a href="#" @click.prevent="load">Retry</a></p>
    </div>

    <template v-else-if="release">
      <p class="meta">
        <select v-model="selectedTag" aria-label="Version">
          <option v-for="r in releases" :key="r.tag" :value="r.tag">
            {{ r.tag }}{{ r.prerelease ? ' (pre-release)' : r.tag === latest?.tag ? ' (latest)' : '' }}
          </option>
        </select>
        released {{ formatDate(release.published) }} &middot;
        <a :href="release.notesUrl" target="_blank" rel="noopener">release notes</a>
      </p>

      <div v-if="release.tag !== latest?.tag" class="warning custom-block">
        <p class="custom-block-title">Not the latest release</p>
        <p>
          You are viewing {{ release.prerelease ? 'a pre-release' : 'an older release' }}.
          <a href="#" @click.prevent="selectedTag = latest?.tag ?? ''">Show {{ latest?.tag }}</a>
        </p>
      </div>

      <div v-if="recommended" class="recommended">
        <VPButton tag="a" size="big" theme="brand" :href="recommended.url" :text="`Download for ${label(recommended)}`" />
        <span>{{ recommended.name }} &middot; {{ formatSize(recommended.size) }}</span>
      </div>

      <table>
        <thead>
          <tr>
            <th>Platform</th>
            <th>File</th>
            <th>Size</th>
            <th>SHA-256</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="a in assets" :key="a.name">
            <td>{{ label(a) }}</td>
            <td><a :href="a.url">{{ a.name }}</a></td>
            <td class="nowrap">{{ formatSize(a.size) }}</td>
            <td><code v-if="a.sha256" class="sha">{{ a.sha256 }}</code><span v-else>&mdash;</span></td>
          </tr>
        </tbody>
      </table>
    </template>
  </div>
</template>

<style scoped>
.meta {
  color: var(--vp-c-text-2);
}

.meta select {
  margin-right: 4px;
  padding: 2px 8px;
  border: 1px solid var(--vp-c-divider);
  border-radius: 6px;
  background: var(--vp-c-bg-soft);
  color: var(--vp-c-text-1);
  font: inherit;
  font-weight: 500;
  cursor: pointer;
}

.recommended {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px 16px;
  margin: 24px 0;
}

.recommended span {
  font-size: 14px;
  color: var(--vp-c-text-2);
}

.recommended :deep(.VPButton) {
  text-decoration: none;
}

.nowrap {
  white-space: nowrap;
}

.sha {
  word-break: break-all;
  font-size: 12px;
}
</style>
