<script setup lang="ts">
import { computed, nextTick, onMounted, ref, watch } from 'vue'
import { useRoute } from 'vue-router'
import type { Game } from '../api'
import { formatSize } from '../utils/format'

const route = useRoute()

const props = withDefaults(
  defineProps<{
    game: Game
    libraryName?: string
    variant?: 'poster' | 'wide' | 'list'
    from?: 'home' | 'all'
    fromLibrary?: string
  }>(),
  {
    variant: 'poster',
  }
)

const imgRef = ref<HTMLImageElement | null>(null)
const failed = ref(false)
const loaded = ref(false)

const imageSrc = computed(() => {
  const assets = props.game.assets
  if (props.variant === 'wide') {
    return assets.cover_wide || assets.hero || assets.cover_p || ''
  }
  if (props.variant === 'list') {
    return assets.cover_p || assets.cover_wide || assets.hero || ''
  }
  return assets.cover_p || ''
})

const detailTo = computed(() => {
  const query: Record<string, string> = {}
  const libId =
    props.fromLibrary ||
    (typeof route.params.id === 'string' && route.params.id ? route.params.id : '') ||
    (typeof route.query.library === 'string' && route.query.library ? route.query.library : '')

  if (libId) {
    query.fromLibrary = libId
  } else if (props.from) {
    query.from = props.from
  } else if (route.path === '/all') {
    query.from = 'all'
  } else if (route.path === '/') {
    query.from = 'home'
  }

  return {
    path: `/games/${encodeURIComponent(props.game.id)}`,
    query,
  }
})

const compactTags = computed(() => props.game.tags.slice(0, 3))

function syncLoaded() {
  if (imgRef.value?.complete && imgRef.value.naturalWidth > 0) {
    loaded.value = true
  }
}

onMounted(syncLoaded)

watch(imageSrc, (next, prev) => {
  if (next === prev) return
  failed.value = false
  loaded.value = false
  nextTick(syncLoaded)
})
</script>

<template>
  <RouterLink
    class="game-card"
    :class="`variant-${variant}`"
    :to="detailTo"
  >
    <template v-if="variant === 'list'">
      <div class="list-thumb">
        <img
          v-if="imageSrc && !failed"
          ref="imgRef"
          :src="imageSrc"
          :alt="game.title"
          loading="lazy"
          :class="{ loaded }"
          @load="loaded = true"
          @error="failed = true"
        >
        <div v-else class="list-thumb-placeholder" aria-hidden="true">
          <span>{{ (game.title || game.folder_name).slice(0, 1) }}</span>
        </div>
      </div>

      <div class="list-main">
        <strong class="card-title">{{ game.title }}</strong>
        <div class="list-sub muted small">
          <span v-if="libraryName" class="chip library-badge">{{ libraryName }}</span>
          <span v-if="game.version">{{ game.version }}</span>
          <span>{{ formatSize(game.size_bytes) }}</span>
          <span v-if="game.category_path.length" class="list-folder" :title="game.category_path.join(' / ')">
            {{ game.category_path.join(' / ') }}
          </span>
          <span class="list-folder">{{ game.folder_name }}</span>
        </div>
      </div>

      <div class="list-meta">
        <span v-if="compactTags.length" class="list-tags">
          <span v-for="t in compactTags" :key="t" class="chip list-tag-chip">{{ t }}</span>
        </span>
        <span
          class="status-badge list-status-badge"
          :class="game.has_metadata ? 'status-active' : 'badge-warning'"
        >
          {{ game.has_metadata ? '已补齐' : '待补齐' }}
        </span>
      </div>
    </template>

    <template v-else>
      <div class="poster" :class="{ 'is-wide': variant === 'wide' }">
        <img
          v-if="imageSrc && !failed"
          ref="imgRef"
          :src="imageSrc"
          :alt="game.title"
          loading="lazy"
          :class="{ loaded }"
          @load="loaded = true"
          @error="failed = true"
        >
        <div v-else class="poster-placeholder">
          <span class="initial">{{ (game.title || game.folder_name).slice(0, 1) }}</span>
          <strong>{{ game.title || game.folder_name }}</strong>
          <small v-if="!game.has_metadata">未补齐元数据</small>
        </div>
      </div>

      <div class="card-info">
        <strong class="card-title">{{ game.title }}</strong>
        <span class="muted">
          {{ game.version ? `${game.version} · ` : '' }}{{ formatSize(game.size_bytes) }}
        </span>
        <span v-if="libraryName" class="chip library-badge">{{ libraryName }}</span>
      </div>
    </template>
  </RouterLink>
</template>
