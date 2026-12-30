<script setup lang="ts">
// The world Kilocore sends, drawn to scale: one 16x16 chunk of grass, two layers of
// dirt and bedrock, with a player on it. Rendered at build time, so it needs no
// JavaScript. Faces of one color share a path, which keeps the markup small.
const N = 16
const W = 20 // half the width of a block
const H = 11 // half its depth on screen
const Z = 22 // its height
const X0 = N * W + 20
const Y0 = 150

const paths = new Map<string, string>()

function face(color: string, points: number[][]) {
  const d = points.map(([x, y, z]) => `${X0 + (x - y) * W},${+(Y0 + (x + y) * H - z * Z).toFixed(1)}`)
  paths.set(color, `${paths.get(color) ?? ''}M${d.join('L')}Z`)
}

/** Same pseudo-random value on every build. */
function noise(a: number, b: number, c: number) {
  const n = Math.sin(a * 127.1 + b * 311.7 + c * 74.7) * 43758.5453
  return n - Math.floor(n)
}
const pick = (colors: string[], a: number, b: number, c: number) => colors[Math.floor(noise(a, b, c) * colors.length)]

const grass = ['#6cc24a', '#74ca50', '#63b743', '#7dd158']
// Left faces are lit, right faces are in shade.
const layers = [
  { left: ['#4d5358', '#5a6167', '#42474c'], right: ['#33383c', '#3d4347', '#2a2e32'] },
  { left: ['#9a6a43', '#a5734a', '#8e613c'], right: ['#74492c', '#7d5032', '#694126'] },
  { left: ['#9a6a43', '#a5734a', '#8e613c'], right: ['#74492c', '#7d5032', '#694126'] },
  { left: ['#9a6a43', '#a5734a', '#8e613c'], right: ['#74492c', '#7d5032', '#694126'] },
]
layers.forEach(({ left, right }, z) => {
  for (let i = 0; i < N; i++) {
    face(pick(left, i, z, 1), [[i, N, z], [i + 1, N, z], [i + 1, N, z + 1], [i, N, z + 1]])
    face(pick(right, i, z, 2), [[N, i, z], [N, i + 1, z], [N, i + 1, z + 1], [N, i, z + 1]])
  }
})
const top = layers.length
for (let i = 0; i < N; i++) {
  // Grass hangs over the upper edge by a different amount on each block.
  const l = 0.25 + 0.25 * noise(i, 5, 3)
  const r = 0.25 + 0.25 * noise(i, 9, 4)
  face('#5dae3f', [[i, N, top - l], [i + 1, N, top - l], [i + 1, N, top], [i, N, top]])
  face('#468c31', [[N, i, top - r], [N, i + 1, top - r], [N, i + 1, top], [N, i, top]])
  for (let j = 0; j < N; j++) {
    face(pick(grass, i, j, 0), [[i, j, top], [i + 1, j, top], [i + 1, j + 1, top], [i, j + 1, top]])
  }
}
const chunk = [...paths]

// The player: boxes from the back to the front.
paths.clear()
function box([x, y, z]: number[], [a, b, c]: number[], [lit, left, right]: string[]) {
  face(left, [[x, y + b, z], [x + a, y + b, z], [x + a, y + b, z + c], [x, y + b, z + c]])
  face(right, [[x + a, y, z], [x + a, y + b, z], [x + a, y + b, z + c], [x + a, y, z + c]])
  face(lit, [[x, y, z + c], [x + a, y, z + c], [x + a, y + b, z + c], [x, y + b, z + c]])
}
const P = [7.6, 7.6, top]
const at = (x: number, y: number, z: number) => [P[0] + x, P[1] + y, P[2] + z]
face('#3f7f2c', [[7.7, 7.5, top], [11.4, 5.6, top], [11.9, 6.4, top], [8.4, 8.6, top]])
box(at(0, 0, 0), [0.5, 0.95, 0.8], ['#33475f', '#2c3e54', '#1f2d3e'])
box(at(0, -0.4, 0.8), [0.5, 0.4, 0.8], ['#ffb27d', '#f39c66', '#c9773f'])
box(at(0, 0, 0.8), [0.5, 0.95, 0.8], ['#ff7a45', '#f0642d', '#c24a1b'])
box(at(0, 0.95, 0.8), [0.5, 0.4, 0.8], ['#ffb27e', '#f39c67', '#c97740'])
box(at(-0.15, 0.07, 1.6), [0.8, 0.8, 0.8], ['#4a2f1f', '#ffc79c', '#dd9b6b'])
const player = [...paths]
</script>

<template>
  <svg
    class="chunk"
    viewBox="0 0 680 620"
    role="img"
    aria-label="A floating piece of flat Minecraft world: grass over dirt over bedrock, with one player standing on it"
  >
    <ellipse cx="340" cy="590" rx="190" ry="20" fill="#5fb0dc" opacity=".55" />
    <path v-for="[c, d] in chunk" :key="c" :fill="c" :stroke="c" stroke-width=".6" :d="d" />
    <path v-for="[c, d] in player" :key="c" :fill="c" :d="d" />
  </svg>
</template>
