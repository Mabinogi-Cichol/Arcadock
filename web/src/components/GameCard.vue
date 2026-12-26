<script setup lang="ts">
import { computed, nextTick, onMounted, ref, watch } from 'vue'
import type { Game } from '../api'
import { formatSize } from '../utils/format'
import { gamePath } from '../utils/slug'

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

const detailTo = computed(() => ({
  path: gamePath(props.game),
  state: { fromLibrary: props.fromLibrary, from: props.from },
}))

const compactTags = computed(() => props.game.tags.slice(0, 3))
const archiveFormat = computed(() => props.game.source_kind === 'archive'
  ? props.game.archive_format?.toUpperCase()
  : undefined)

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
          <span v-if="archiveFormat" class="chip archive-badge">{{ archiveFormat }}</span>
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
          {{ game.version ? `${game.version} · ` : '' }}{{ formatSize(game.size_bytes) }}{{ archiveFormat ? ` · ${archiveFormat}` : '' }}
        </span>
        <span v-if="libraryName" class="chip library-badge">{{ libraryName }}</span>
      </div>
    </template>
  </RouterLink>
</template>

<style scoped>
.game-card {
  min-width: 0;
}
.poster {
  aspect-ratio: 2/3;
  overflow: hidden;
  border-radius: 12px;
  background: var(--surface2);
  border: 1px solid var(--line);
  box-shadow: var(--shadow);
}
.poster img {
  width: 100%;
  height: 100%;
  object-fit: cover;
  display: block;
}
.poster-placeholder {
  height: 100%;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  text-align: center;
  gap: 12px;
  padding: 18px;
  background: var(--poster-placeholder-bg);
  color: var(--media-text);
  overflow-wrap: anywhere;
}
.poster-placeholder small {
  opacity: .7;
}
.initial {
  font-size: 52px;
  font-weight: 700;
  opacity: .45;
}
.card-info {
  padding: 13px 2px;
  display: flex;
  flex-direction: column;
  gap: 7px;
  font-size: 12px;
}
.card-title {
  min-width: 0;
  overflow-wrap: anywhere;
  font-size: 14px;
  display: -webkit-box;
  -webkit-line-clamp: 2;
  -webkit-box-orient: vertical;
  overflow: hidden;
}
.library-badge {
  align-self: start;
}
.card-info { font-variant-numeric: tabular-nums; }

.poster.is-wide {
  aspect-ratio: 16 / 9;
}

.game-card.variant-list {
  display: flex;
  align-items: center;
  gap: 14px;
  padding: 10px 14px;
  border-radius: 10px;
  background: var(--card-fill);
  border: 1px solid var(--stroke-subtle);
}

.list-thumb {
  width: 44px;
  aspect-ratio: 2 / 3;
  border-radius: 6px;
  overflow: hidden;
  flex: none;
  background: var(--surface2);
  border: 1px solid var(--stroke-subtle);
}

.list-thumb img {
  width: 100%;
  height: 100%;
  object-fit: cover;
  display: block;
  opacity: 0;
  transition: opacity 200ms ease;
}

.list-thumb img.loaded {
  opacity: 1;
}

.list-thumb-placeholder {
  width: 100%;
  height: 100%;
  display: flex;
  align-items: center;
  justify-content: center;
  font-weight: 700;
  color: var(--text-secondary);
}

.list-main {
  min-width: 0;
  flex: 1;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.list-sub {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}

.archive-badge {
  padding: 2px 7px;
  border-radius: 999px;
  color: var(--text-secondary);
  font-size: 11px;
  font-weight: 600;
  max-width: 100%;
  overflow-wrap: anywhere;
}

.list-folder {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 280px;
  opacity: 0.78;
}

.list-meta {
  display: flex;
  align-items: center;
  gap: 10px;
  flex: none;
}

.list-tags {
  display: flex;
  align-items: center;
  gap: 6px;
}

.list-tag-chip {
  padding: 3px 8px;
  font-size: 11px;
}

.list-status-badge {
  flex: none;
}

@media (hover: hover) and (pointer: fine) {
  .game-card.variant-list:hover {
    transform: none;
    background: var(--layer-secondary);
    border-color: var(--stroke-elevation);
  }
}

@media (max-width: 820px) {
  .list-tags, .list-folder {
    display: none;
  }
}
</style>
