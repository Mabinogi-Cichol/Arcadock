<script setup lang="ts">
import { computed, nextTick, onDeactivated, onMounted, ref, watch } from 'vue'
import { api, type Game } from '../api'
import { useContextMenu } from '../composables/useContextMenu'
import { isAdmin } from '../state/auth'
import { toast } from '../state/toast'
import { formatSize } from '../utils/format'
import { platforms } from '../state/meta'
import { platformName } from '../utils/platform'
import { gamePath } from '../utils/slug'
import FluentIcon from './FluentIcon.vue'

const props = withDefaults(
  defineProps<{
    game: Game
    libraryName?: string
    showPlatform?: boolean
    variant?: 'poster' | 'wide' | 'list'
    from?: 'home' | 'all'
    fromLibrary?: string
    assetStamp?: number
  }>(),
  {
    variant: 'poster',
  }
)

const emit = defineEmits<{ scrape: [game: Game]; manage: [game: Game] }>()

const imgRef = ref<HTMLImageElement | null>(null)
const failed = ref(false)
const loaded = ref(false)

const cover = computed(() => {
  const assets = props.game.assets
  if (props.variant === 'wide') {
    return assets.cover_wide || assets.hero || assets.cover_p || ''
  }
  if (props.variant === 'list') {
    return assets.cover_p || assets.cover_wide || assets.hero || ''
  }
  return assets.cover_p || ''
})
const imageSrc = computed(() => cover.value && props.assetStamp
  ? `${cover.value}?v=${props.assetStamp}`
  : cover.value)

const detailTo = computed(() => ({
  path: gamePath(props.game),
  state: { fromLibrary: props.fromLibrary, from: props.from },
}))

const compactTags = computed(() => props.game.tags.slice(0, 3))
const archiveFormat = computed(() => props.game.source_kind === 'archive'
  ? props.game.archive_format?.toUpperCase()
  : undefined)

const romFormat = computed(() => {
  const format = props.game.rom_format?.toUpperCase()
  if (!format) return undefined
  if (platformLabel.value && platformLabel.value.toUpperCase() === format) return undefined
  return format
})
const platformLabel = computed(() => {
  const id = props.game.platform
  return props.showPlatform && id && id !== 'pc' ? platformName(platforms.value, id, true) : ''
})

const trigger = ref<HTMLButtonElement>()
const menu = ref<HTMLElement>()
const { openMenu, close } = useContextMenu<boolean>(target =>
  Boolean(trigger.value?.contains(target) || menu.value?.contains(target))
)
const menuPosition = ref({ left: 0, top: 0 })
const downloadUrl = ref<string | null>(null)
const isArchive = computed(() => props.game.source_kind === 'archive')
const isRom = computed(() => props.game.source_kind === 'rom')
const needsDetail = computed(() => isArchive.value || isRom.value)
let menuRequest = 0

watch(openMenu, (visible, _, onCleanup) => {
  if (!visible) return
  window.addEventListener('scroll', close, true)
  window.addEventListener('resize', close)
  onCleanup(() => {
    window.removeEventListener('scroll', close, true)
    window.removeEventListener('resize', close)
  })
})
onDeactivated(close)

async function showMenu(event: MouseEvent) {
  const anchored = event.type === 'click'
  if (anchored && openMenu.value) {
    close()
    return
  }
  const request = ++menuRequest
  const { id } = props.game
  const anchor = trigger.value!.getBoundingClientRect()
  const x = anchored ? anchor.right : event.clientX
  const y = anchored ? anchor.bottom + 6 : event.clientY
  downloadUrl.value = needsDetail.value ? '' : `/api/v1/games/${encodeURIComponent(id)}/download`
  if (needsDetail.value && props.game.file_count <= 1) downloadUrl.value = null
  openMenu.value = true
  await nextTick()
  if (request !== menuRequest || !menu.value) return
  positionMenu(menu.value, x, y, anchored)
  if (downloadUrl.value === null) {
    try {
      const detail = await api.game(id)
      if (request !== menuRequest || !openMenu.value) return
      downloadUrl.value = detail.source_file_name ? detail.download_url || '' : ''
    } catch {
      if (request !== menuRequest || !openMenu.value) return
      close()
      toast(isRom.value ? '无法读取 ROM 下载信息' : '无法读取归档下载信息')
      return
    }
    await nextTick()
  }
  if (request !== menuRequest || !menu.value) return
  positionMenu(menu.value, x, y, anchored)
  if (!menu.value.contains(document.activeElement)) {
    menu.value.querySelector<HTMLElement>('[role="menuitem"]')?.focus({ preventScroll: true })
  }
}

function positionMenu(element: HTMLElement, x: number, y: number, anchored: boolean) {
  const { offsetWidth, offsetHeight } = element
  menuPosition.value = {
    left: Math.max(8, Math.min(anchored ? x - offsetWidth : x, window.innerWidth - offsetWidth - 8)),
    top: Math.max(8, Math.min(y, window.innerHeight - offsetHeight - 8)),
  }
}

function closeAndFocus() {
  trigger.value?.focus({ preventScroll: true })
  close()
}

function onMenuKeydown(event: KeyboardEvent) {
  if (event.key === 'Escape') {
    event.preventDefault()
    closeAndFocus()
    return
  }
  if (!['ArrowUp', 'ArrowDown', 'Home', 'End'].includes(event.key)) return
  event.preventDefault()
  const items = Array.from(menu.value!.querySelectorAll<HTMLElement>('[role="menuitem"]'))
  const index = items.indexOf(document.activeElement as HTMLElement)
  const next = event.key === 'Home' ? 0 : event.key === 'End' ? items.length - 1
    : (index + (event.key === 'ArrowUp' ? -1 : 1) + items.length) % items.length
  items[next]?.focus()
}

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
  <div
    class="game-card-shell"
    :class="{ 'is-menu-open': openMenu }"
    @contextmenu.prevent.stop="showMenu"
  >
    <RouterLink class="game-card" :class="`variant-${variant}`" :to="detailTo">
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
            <span v-if="platformLabel" class="chip">{{ platformLabel }}</span>
            <span v-if="romFormat" class="chip">{{ romFormat }}</span>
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
            {{ game.version ? `${game.version} · ` : '' }}{{ formatSize(game.size_bytes) }}{{ archiveFormat ? ` · ${archiveFormat}` : '' }}{{ platformLabel ? ` · ${platformLabel}` : '' }}{{ romFormat ? ` · ${romFormat}` : '' }}
          </span>
          <span v-if="libraryName" class="chip library-badge">{{ libraryName }}</span>
        </div>
      </template>
    </RouterLink>
    <div class="card-menu-anchor">
      <button
        ref="trigger"
        type="button"
        class="card-menu-trigger"
        aria-haspopup="menu"
        :aria-expanded="Boolean(openMenu)"
        :aria-label="`${game.title} 快捷操作`"
        @click.stop.prevent="showMenu"
      >
        <FluentIcon name="more" />
      </button>
    </div>
    <Teleport to="body">
      <div
        v-if="openMenu"
        ref="menu"
        class="card-dropdown modal-surface game-card-dropdown"
        role="menu"
        :aria-label="`${game.title} 快捷操作`"
        :style="{ left: `${menuPosition.left}px`, top: `${menuPosition.top}px` }"
        @keydown="onMenuKeydown"
      >
        <span v-if="downloadUrl === null" class="dropdown-item" role="status">正在读取下载信息…</span>
        <a v-else-if="downloadUrl" class="dropdown-item" role="menuitem" :href="downloadUrl" download @click="closeAndFocus">
          直接下载
        </a>
        <RouterLink v-else :to="detailTo" class="dropdown-item" role="menuitem" @click="close">
          {{ isRom ? '查看文件并下载' : '查看分卷并下载' }}
        </RouterLink>
        <template v-if="isAdmin">
          <button type="button" class="dropdown-item" role="menuitem" @click="closeAndFocus(); emit('scrape', game)">
            在线刮削识别
          </button>
          <button type="button" class="dropdown-item" role="menuitem" @click="closeAndFocus(); emit('manage', game)">
            预配置与素材管理
          </button>
        </template>
      </div>
    </Teleport>
  </div>
</template>

<style scoped>
.game-card-shell {
  min-width: 0;
  position: relative;
}
.game-card {
  display: block;
}
.game-card-shell .card-menu-trigger {
  width: 36px;
  height: 36px;
  opacity: 0;
}
.game-card-shell:hover .card-menu-trigger,
.game-card-shell:focus-within .card-menu-trigger,
.game-card-shell.is-menu-open .card-menu-trigger {
  opacity: 1;
}
@media (any-pointer: coarse) {
  .game-card-shell .card-menu-trigger {
    opacity: 1;
  }
}
.game-card-dropdown {
  position: fixed;
  right: auto;
  width: max-content;
  max-width: calc(100vw - 16px);
  z-index: 70;
}
.game-card-dropdown .dropdown-item {
  display: flex;
  justify-content: flex-start;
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
  padding: 10px 54px 10px 14px;
  border-radius: 10px;
  background: var(--card-fill);
  border: 1px solid var(--stroke-subtle);
}
.variant-list + .card-menu-anchor {
  top: 50%;
  translate: 0 -50%;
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
