<script setup lang="ts">
import { computed, nextTick, onMounted, ref, watch } from 'vue'
import FluentIcon from './FluentIcon.vue'

const props = withDefaults(
  defineProps<{
    libraryId: string
    name: string
    coverUrl?: string | null
    previewCovers?: string[]
    loading?: boolean
  }>(),
  {
    coverUrl: null,
    previewCovers: () => [],
    loading: false,
  }
)

const customImgRef = ref<HTMLImageElement | null>(null)
const customLoaded = ref(false)
const customFailed = ref(false)
const failedCollageUrls = ref<Set<string>>(new Set())
const loadedCollageUrls = ref<Set<string>>(new Set())

const showCustom = computed(() => Boolean(props.coverUrl) && !customFailed.value)

const validCollageCovers = computed(() => {
  const unique = new Set<string>()
  const result: string[] = []
  for (const url of props.previewCovers || []) {
    if (!url || failedCollageUrls.value.has(url) || unique.has(url)) continue
    unique.add(url)
    result.push(url)
    if (result.length >= 4) break
  }
  return result
})

const showCollage = computed(() => !showCustom.value && validCollageCovers.value.length > 0)

const initial = computed(() => {
  const trimmed = (props.name || props.libraryId || '').trim()
  return trimmed ? trimmed.slice(0, 1).toUpperCase() : ''
})

// 基于 libraryId 生成稳定的低饱和度色相索引，适配浅/深双主题
const gradientTone = computed(() => {
  let hash = 2166136261
  const key = props.libraryId || props.name || 'arcadock'
  for (let i = 0; i < key.length; i++) {
    hash ^= key.charCodeAt(i)
    hash = Math.imul(hash, 16777619)
  }
  return Math.abs(hash) % 6
})

function syncCustomLoaded() {
  if (customImgRef.value?.complete && customImgRef.value.naturalWidth > 0) {
    customLoaded.value = true
  }
}

function onCollageLoad(url: string) {
  if (loadedCollageUrls.value.has(url)) return
  const next = new Set(loadedCollageUrls.value)
  next.add(url)
  loadedCollageUrls.value = next
}

function onCollageError(url: string) {
  if (failedCollageUrls.value.has(url)) return
  const next = new Set(failedCollageUrls.value)
  next.add(url)
  failedCollageUrls.value = next
}

onMounted(syncCustomLoaded)

watch(
  () => props.coverUrl,
  (next, prev) => {
    if (next === prev) return
    customLoaded.value = false
    customFailed.value = false
    nextTick(syncCustomLoaded)
  }
)

watch(
  () => props.previewCovers,
  () => {
    failedCollageUrls.value = new Set()
    loadedCollageUrls.value = new Set()
  },
  { deep: true }
)
</script>

<template>
  <div class="library-cover" :class="`tone-${gradientTone}`">
    <img
      v-if="showCustom"
      ref="customImgRef"
      class="library-cover-img"
      :class="{ loaded: customLoaded }"
      :src="coverUrl!"
      :alt="name"
      loading="lazy"
      @load="customLoaded = true"
      @error="customFailed = true"
    >

    <div
      v-else-if="showCollage"
      class="library-cover-collage"
      :class="`count-${validCollageCovers.length}`"
    >
      <div
        v-for="(url, index) in validCollageCovers"
        :key="url"
        class="collage-tile"
        :class="`tile-${index}`"
      >
        <img
          :src="url"
          alt=""
          loading="lazy"
          :class="{ loaded: loadedCollageUrls.has(url) }"
          @load="onCollageLoad(url)"
          @error="onCollageError(url)"
        >
      </div>
    </div>

    <div v-else class="library-cover-placeholder" aria-hidden="true">
      <span v-if="initial" class="placeholder-initial">{{ initial }}</span>
      <FluentIcon v-else name="library" class="placeholder-icon" />
    </div>

    <div v-if="showCustom || showCollage" class="library-cover-vignette" aria-hidden="true"></div>

    <Transition name="fade-scale">
      <div v-if="loading" class="library-cover-loading" role="status" aria-live="polite">
        <FluentIcon name="refresh" class="spinning" />
        <span>正在扫描…</span>
      </div>
    </Transition>
  </div>
</template>

<style scoped>
.library-cover {
  position: relative;
  width: 100%;
  aspect-ratio: 16 / 9;
  overflow: hidden;
  background: var(--surface2);
  isolation: isolate;
}

.library-cover-img {
  width: 100%;
  height: 100%;
  object-fit: cover;
  display: block;
  opacity: 0;
  transition: opacity 240ms ease, transform 280ms var(--ease-out-expo);
}

.library-cover-img.loaded {
  opacity: 1;
}

.library-cover-collage {
  width: 100%;
  height: 100%;
  display: grid;
  gap: 2px;
  background: var(--bg-mica-alt);
}

.library-cover-collage.count-1 {
  grid-template-columns: 1fr;
  grid-template-rows: 1fr;
}

.library-cover-collage.count-2 {
  grid-template-columns: repeat(2, 1fr);
  grid-template-rows: 1fr;
}

.library-cover-collage.count-3 {
  grid-template-columns: 1.25fr 1fr;
  grid-template-rows: repeat(2, 1fr);
}

.library-cover-collage.count-3 .tile-0 {
  grid-row: 1 / 3;
}

.library-cover-collage.count-4 {
  grid-template-columns: repeat(2, 1fr);
  grid-template-rows: repeat(2, 1fr);
}

.collage-tile {
  position: relative;
  overflow: hidden;
  background: var(--layer-secondary);
}

.collage-tile img {
  width: 100%;
  height: 100%;
  object-fit: cover;
  display: block;
  opacity: 0;
  transition: opacity 240ms ease, transform 280ms var(--ease-out-expo);
}

.collage-tile img.loaded {
  opacity: 1;
}

.library-cover-vignette {
  position: absolute;
  inset: 0;
  pointer-events: none;
  background: var(--cover-vignette);
}

.library-cover-placeholder {
  width: 100%;
  height: 100%;
  display: flex;
  align-items: center;
  justify-content: center;
  color: var(--cover-placeholder-text);
}

.placeholder-initial {
  font-size: clamp(32px, 5vw, 48px);
  font-weight: 700;
  letter-spacing: -0.02em;
  text-shadow: var(--cover-placeholder-shadow);
}

.placeholder-icon {
  width: 40px;
  height: 40px;
  opacity: 0.78;
}

.library-cover.tone-0 { background: linear-gradient(135deg, #2b4560 0%, #1c2838 100%); }
.library-cover.tone-1 { background: linear-gradient(135deg, #3f3b5c 0%, #232035 100%); }
.library-cover.tone-2 { background: linear-gradient(135deg, #2b4c47 0%, #192d2a 100%); }
.library-cover.tone-3 { background: linear-gradient(135deg, #563e38 0%, #2f201d 100%); }
.library-cover.tone-4 { background: linear-gradient(135deg, #2c4a58 0%, #1b2d36 100%); }
.library-cover.tone-5 { background: linear-gradient(135deg, #4b4358 0%, #282330 100%); }

:root[data-theme=light] .library-cover.tone-0 { background: linear-gradient(135deg, #b8cde3 0%, #8eaec9 100%); }
:root[data-theme=light] .library-cover.tone-1 { background: linear-gradient(135deg, #cac6e3 0%, #a9a2cc 100%); }
:root[data-theme=light] .library-cover.tone-2 { background: linear-gradient(135deg, #b7d7d0 0%, #8bbab0 100%); }
:root[data-theme=light] .library-cover.tone-3 { background: linear-gradient(135deg, #e0c7be 0%, #c6a194 100%); }
:root[data-theme=light] .library-cover.tone-4 { background: linear-gradient(135deg, #b8d3df 0%, #8fb3c4 100%); }
:root[data-theme=light] .library-cover.tone-5 { background: linear-gradient(135deg, #d3cbe0 0%, #b3a7c7 100%); }

.library-cover-loading {
  position: absolute;
  inset: 0;
  z-index: 3;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 8px;
  background: var(--media-loading-bg);
  backdrop-filter: blur(6px);
  color: var(--media-text);
  font-size: 13px;
  font-weight: 500;
}

.library-cover-loading .fluent-icon {
  width: 22px;
  height: 22px;
}

@media (prefers-reduced-motion: reduce) {
  .library-cover-img, .collage-tile img {
    transition-duration: 100ms !important;
  }
}
</style>
