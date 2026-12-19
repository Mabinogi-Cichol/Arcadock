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
