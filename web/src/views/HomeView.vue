<script setup lang="ts">
import { useContextMenu } from '../composables/useContextMenu'
import { useLibraryActions } from '../composables/useLibraryActions'
import { computed, nextTick, onActivated, onMounted, onUnmounted, ref, watch } from 'vue'
import { onBeforeRouteLeave, useRoute, useRouter } from 'vue-router'
import { api, type AdminLibrary, type Detail, type Game, type Library } from '../api'
import { isAdmin } from '../state/auth'
import { activeScrapeJobs, jobPercent, scanPercent } from '../state/tasks'
import { catalog } from '../state/catalog'
import { errorMessage } from '../utils/validation'
import { toast } from '../state/toast'
import { formatSize } from '../utils/format'
import { libraryPath } from '../utils/slug'
import FluentIcon from '../components/FluentIcon.vue'
import GameCard from '../components/GameCard.vue'
import GameManageDrawer from '../components/GameManageDrawer.vue'
import GameScrapeDialog from '../components/GameScrapeDialog.vue'
import LibraryCover from '../components/LibraryCover.vue'
import LibraryImageDialog from '../components/LibraryImageDialog.vue'
import LibraryJobDialog from '../components/LibraryJobDialog.vue'
import LibraryScrapeDialog from '../components/LibraryScrapeDialog.vue'
import ProgressRing from '../components/ProgressRing.vue'

defineOptions({ name: 'HomeView' })

const SHELF_LIMIT = 12

const route = useRoute()
const router = useRouter()
const libraryActions = useLibraryActions()
const globalSearch = ref('')
const gameEditor = ref<{ kind: 'scrape' | 'manage'; game: Detail }>()
const assetStamps = ref<Record<string, number>>({})
let loadingGameEditor = false

async function openGameEditor(kind: 'scrape' | 'manage', game: Game) {
  if (loadingGameEditor || !isAdmin.value) return
  const path = route.path
  loadingGameEditor = true
  try {
    const detail = await api.game(game.id)
    if (route.path === path && isAdmin.value) gameEditor.value = { kind, game: detail }
  } catch (e) {
    toast(`读取游戏详情失败：${errorMessage(e)}`)
  } finally {
    loadingGameEditor = false
  }
}

const openScrape = (game: Game) => openGameEditor('scrape', game)
const openManage = (game: Game) => openGameEditor('manage', game)

function onGameUpdated(game: Detail) {
  if (gameEditor.value) gameEditor.value.game = game
  assetStamps.value[game.id] = Date.now()
  const index = games.value.findIndex(item => item.id === game.id)
  if (index !== -1) games.value[index] = { ...game, tags: game.steam.tags }
}

function submitGlobalSearch() {
  const q = globalSearch.value.trim()
  if (q) void router.push({ name: 'all-games', query: { q } })
}

const games = ref<Game[]>([])
const hasLoaded = ref(false)
const error = ref('')
const { openMenu: openMenuId, toggle: toggleCardMenu, close: closeCardMenu } =
  useContextMenu<string>(target => Boolean(target.closest('.card-menu-anchor')))
const loadingScanLibrary = ref(false)
const scrapingLibrary = ref<AdminLibrary | null>(null)
const scanningAll = ref(false)
const imageEditing = ref<Library | null>(null)
const jobLibrary = ref<Library | null>(null)

function activeJobFor(id: string) {
  return activeScrapeJobs.value.find(job => job.library_id === id)
}

const trackRefs = new Map<string, HTMLElement>()
const scrollState = ref<Record<string, { left: boolean; right: boolean }>>({})

const gamesByLibrary = computed(() => {
  const map = new Map<string, Game[]>()
  for (const game of games.value) {
    const list = map.get(game.library_id)
    if (list) {
      list.push(game)
    } else {
      map.set(game.library_id, [game])
    }
  }
  return map
})

const shelves = computed(() => {
  return catalog.libraries
    .map(lib => {
      const list = gamesByLibrary.value.get(lib.id) || []
      return {
        library: lib,
        total: list.length,
        items: list.slice(0, SHELF_LIMIT),
      }
    })
    .filter(shelf => shelf.total > 0)
})

function setTrackRef(id: string, el: unknown) {
  if (el instanceof HTMLElement) {
    trackRefs.set(id, el)
  } else {
    trackRefs.delete(id)
  }
}

function updateScrollState(id: string) {
  const el = trackRefs.get(id)
  if (!el) return
  const maxScroll = Math.max(0, el.scrollWidth - el.clientWidth)
  const left = el.scrollLeft > 4
  const right = maxScroll > 4 && el.scrollLeft < maxScroll - 4
  const prev = scrollState.value[id]
  if (!prev || prev.left !== left || prev.right !== right) {
    scrollState.value = {
      ...scrollState.value,
      [id]: { left, right },
    }
  }
}

function updateAllScrollStates() {
  for (const shelf of shelves.value) {
    updateScrollState(shelf.library.id)
  }
}

function scrollShelf(id: string, direction: -1 | 1) {
  const el = trackRefs.get(id)
  if (!el) return
  const distance = Math.max(280, Math.floor(el.clientWidth * 0.78))
  el.scrollBy({
    left: direction * distance,
    behavior: window.matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth',
  })
}

let requestId = 0

async function loadGames() {
  const current = ++requestId
  error.value = ''
  try {
    const data = await api.games()
    if (current === requestId) {
      games.value = data.games
    }
  } catch (e) {
    if (current === requestId) {
      error.value = errorMessage(e)
    }
  } finally {
    if (current === requestId) {
      hasLoaded.value = true
      await nextTick()
      updateAllScrollStates()
    }
  }
}

watch(
  () => catalog.revision,
  () => {
    loadGames()
  },
  { immediate: true }
)

watch(shelves, async () => {
  await nextTick()
  updateAllScrollStates()
})

function isScanning(id: string) {
  return Boolean(catalog.libraries.find(lib => lib.id === id)?.scanning)
}

function goLibrary(lib: Library) {
  router.push(libraryPath(lib))
}

function goConsoleLibraries() {
  closeCardMenu()
  router.push({ path: '/console', query: { tab: 'libraries' } })
}

function openImageDialog(lib: Library) {
  closeCardMenu()
  imageEditing.value = lib
}

async function openScanLibrary(lib: Library) {
  closeCardMenu()
  if (loadingScanLibrary.value) return
  loadingScanLibrary.value = true
  try {
    const { libraries } = await api.adminLibraries()
    scrapingLibrary.value = libraries.find(library => library.id === lib.id) ?? null
    if (!scrapingLibrary.value) toast('未找到该游戏库的配置信息')
  } catch (e) {
    toast(`读取游戏库配置失败：${errorMessage(e)}`)
  } finally {
    loadingScanLibrary.value = false
  }
}

async function rescanAll() {
  if (scanningAll.value) return
  scanningAll.value = true
  try {
    const data = await libraryActions.scanAll()
    toast(`扫描完成：耗时 ${data.duration_ms} ms · ${data.scan_errors.length} 条异常`)
  } catch (e) {
    toast(`扫描失败：${errorMessage(e)}`)
  } finally {
    scanningAll.value = false
  }
}

const coverUpdated = (url: string | null) => libraryActions.coverUpdated(imageEditing, url)

let savedScroll: { path: string; top: number } | undefined

onBeforeRouteLeave((_, from) => {
  gameEditor.value = undefined
  savedScroll = { path: from.fullPath, top: window.scrollY }
})

onActivated(async () => {
  await nextTick()
  requestAnimationFrame(() => {
    if (savedScroll?.path === route.fullPath) {
      window.scrollTo({ top: savedScroll.top, behavior: 'instant' })
    }
    updateAllScrollStates()
  })
})

onMounted(() => {
  window.addEventListener('resize', updateAllScrollStates)
})

onUnmounted(() => {
  window.removeEventListener('resize', updateAllScrollStates)
})
</script>

<template>
  <div class="page home-page">
    <section class="home-section">
      <header class="page-heading home-heading">
        <div>
          <h1>我的游戏库</h1>
        </div>
        <form class="search home-search" role="search" @submit.prevent="submitGlobalSearch">
          <FluentIcon name="search" />
          <input
            v-model="globalSearch"
            type="search"
            aria-label="搜索全部游戏"
            placeholder="搜索全部游戏标题、文件夹或标签…"
          >
          <button type="submit" :disabled="!globalSearch.trim()">搜索</button>
        </form>
      </header>

      <div v-if="!catalog.libraries.length && catalog.revision === 0" class="home-library-grid">
        <div v-for="i in 3" :key="i" class="skeleton home-library-skeleton"></div>
      </div>

      <div v-else-if="!catalog.libraries.length && catalog.revision > 0" class="empty">
        <div class="empty-icon">
          <FluentIcon name="library" />
        </div>
        <h2>暂无可访问的游戏库</h2>
        <p v-if="isAdmin">尚未配置任何游戏库，请前往控制台创建。</p>
        <p v-else>当前账号尚未分配游戏库权限，请联系管理员处理。</p>
        <RouterLink v-if="isAdmin" :to="{ path: '/console', query: { tab: 'libraries' } }" class="button primary">
          前往游戏库管理
        </RouterLink>
      </div>

      <div v-else class="home-library-grid">
        <article
          v-for="lib in catalog.libraries"
          :key="lib.id"
          class="home-library-card"
          :class="{ 'is-menu-open': openMenuId === lib.id }"
          tabindex="0"
          role="link"
          :aria-label="`浏览 ${lib.name}`"
          @click="goLibrary(lib)"
          @keydown.enter.self="goLibrary(lib)"
        >
          <div class="home-library-media">
            <LibraryCover
              :library-id="lib.id"
              :name="lib.name"
              :cover-url="lib.cover_url"
              :key="JSON.stringify(lib.preview_covers)"
              :preview-covers="lib.preview_covers"
            />

            <button
              v-if="isAdmin && (isScanning(lib.id) || activeJobFor(lib.id))"
              type="button"
              class="modal-surface library-job-badge"
              :aria-label="isScanning(lib.id)
                ? (scanPercent(lib) !== undefined
                  ? `「${lib.name}」扫描 ${scanPercent(lib)}%，查看明细`
                  : `「${lib.name}」正在扫描，查看明细`)
                : `「${lib.name}」刮削 ${jobPercent(activeJobFor(lib.id)!)}%，查看明细`"
              @click.stop="jobLibrary = lib"
            >
              <ProgressRing :percent="isScanning(lib.id) ? scanPercent(lib) : jobPercent(activeJobFor(lib.id)!)" />
            </button>
            <div
              v-else-if="isScanning(lib.id) || activeJobFor(lib.id)"
              class="modal-surface library-job-badge"
              role="status"
              :aria-label="isScanning(lib.id)
                ? (scanPercent(lib) !== undefined ? `「${lib.name}」扫描 ${scanPercent(lib)}%` : `「${lib.name}」正在扫描`)
                : `「${lib.name}」刮削 ${jobPercent(activeJobFor(lib.id)!)}%`"
            >
              <ProgressRing :percent="isScanning(lib.id) ? scanPercent(lib) : jobPercent(activeJobFor(lib.id)!)" />
            </div>

            <div
              v-if="isAdmin"
              class="card-menu-anchor home-card-menu"
              @click.stop
            >
              <button
                type="button"
                class="card-menu-trigger"
                aria-haspopup="menu"
                :aria-expanded="openMenuId === lib.id"
                :aria-label="`${lib.name} 管理菜单`"
                @click.stop="toggleCardMenu(lib.id)"
              >
                <FluentIcon name="more" />
              </button>

              <Transition name="fade-scale">
                <div
                  v-if="openMenuId === lib.id"
                  class="card-dropdown modal-surface"
                  role="menu"
                  @click.stop
                >
                  <button
                    type="button"
                    class="dropdown-item"
                    role="menuitem"
                    :disabled="loadingScanLibrary || isScanning(lib.id) || activeScrapeJobs.some(job => job.library_id === lib.id)"
                    @click="openScanLibrary(lib)"
                  >
                    <span class="dropdown-item-label">
                      <FluentIcon name="refresh" :class="{ spinning: isScanning(lib.id) }" />
                      <span>扫描此库</span>
                    </span>
                  </button>

                  <button
                    type="button"
                    class="dropdown-item"
                    role="menuitem"
                    @click="openImageDialog(lib)"
                  >
                    <span class="dropdown-item-label">
                      <FluentIcon name="image" />
                      <span>修改封面</span>
                    </span>
                  </button>

                  <button
                    type="button"
                    class="dropdown-item"
                    role="menuitem"
                    @click="goConsoleLibraries"
                  >
                    <span class="dropdown-item-label">
                      <FluentIcon name="settings" />
                      <span>前往控制台管理</span>
                    </span>
                  </button>
                </div>
              </Transition>
            </div>
          </div>

          <div class="home-library-info">
            <strong class="home-library-name" :title="lib.name">{{ lib.name }}</strong>
            <span class="muted small">
              {{ lib.game_count }} 款 · {{ formatSize(lib.total_size_bytes) }}
            </span>
          </div>
        </article>
      </div>
    </section>

    <template v-if="catalog.libraries.length">
      <div v-if="!hasLoaded" class="home-section">
        <div class="home-shelf-skeleton">
          <div v-for="i in 6" :key="i" class="skeleton"></div>
        </div>
      </div>

      <div v-else-if="error" class="empty">
        <h2>无法加载游戏列表</h2>
        <p>{{ error }}</p>
        <button @click="loadGames">重试</button>
      </div>

      <div v-else-if="!shelves.length" class="empty">
        <div class="empty-icon">
          <FluentIcon name="all" />
        </div>
        <h2>这里还没有游戏</h2>
        <p>已挂载的游戏库为空，或尚未完成扫描。</p>
        <button
          v-if="isAdmin"
          type="button"
          class="primary"
          :disabled="scanningAll"
          @click="rescanAll"
        >
          <FluentIcon name="refresh" :class="{ spinning: scanningAll }" />
          <span>{{ scanningAll ? '正在扫描…' : '立即扫描' }}</span>
        </button>
      </div>

      <section
        v-for="shelf in shelves"
        v-else
        :key="shelf.library.id"
        class="home-section home-shelf"
      >
        <div class="shelf-header">
          <div class="shelf-title-group">
            <h2>{{ shelf.library.name }}</h2>
            <span class="count">{{ shelf.total }}</span>
          </div>
          <RouterLink
            :to="libraryPath(shelf.library)"
            class="shelf-more-link"
          >
            <span>查看全部</span>
            <FluentIcon name="chevron-right" />
          </RouterLink>
        </div>

        <div class="shelf-viewport">
          <button
            v-show="scrollState[shelf.library.id]?.left"
            type="button"
            class="shelf-arrow shelf-arrow-left"
            :aria-label="`向左滚动 ${shelf.library.name}`"
            @click="scrollShelf(shelf.library.id, -1)"
          >
            <FluentIcon name="chevron-left" />
          </button>

          <div
            :ref="el => setTrackRef(shelf.library.id, el)"
            class="shelf-track"
            @scroll="updateScrollState(shelf.library.id)"
          >
            <GameCard
              v-for="game in shelf.items"
              :key="game.id"
              :game="game"
              variant="poster"
              from="home"
              :show-platform="shelf.library.content_type === 'rom' && !shelf.library.platform"
              class="shelf-card"
              :asset-stamp="assetStamps[game.id]"
              @scrape="openScrape"
              @manage="openManage"
            />
          </div>

          <button
            v-show="scrollState[shelf.library.id]?.right"
            type="button"
            class="shelf-arrow shelf-arrow-right"
            :aria-label="`向右滚动 ${shelf.library.name}`"
            @click="scrollShelf(shelf.library.id, 1)"
          >
            <FluentIcon name="chevron-right" />
          </button>
        </div>
      </section>
    </template>

    <GameScrapeDialog
      v-if="isAdmin && gameEditor?.kind === 'scrape'"
      :game="gameEditor.game"
      @close="gameEditor = undefined"
      @applied="onGameUpdated"
    />
    <GameManageDrawer
      v-if="isAdmin && gameEditor?.kind === 'manage'"
      :game="gameEditor.game"
      :stamp="catalog.revision"
      @close="gameEditor = undefined"
      @updated="onGameUpdated"
    />

    <LibraryScrapeDialog
      v-if="isAdmin && scrapingLibrary"
      :library="scrapingLibrary"
      @close="scrapingLibrary = null"
    />

    <LibraryJobDialog
      v-if="isAdmin && jobLibrary"
      :library="jobLibrary"
      @close="jobLibrary = null"
    />

    <LibraryImageDialog
      v-if="imageEditing"
      :library="imageEditing"
      @close="imageEditing = null"
      @updated="coverUpdated"
    />
  </div>
</template>

<style scoped>
.home-section + .home-section {
  margin-top: 40px;
}

.home-heading {
  margin-bottom: 20px;
}

.home-search {
  width: min(420px, 100%);
  min-width: 0;
}

.home-search input {
  min-width: 0;
}

.home-search button {
  flex: none;
}

.home-library-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(230px, 1fr));
  gap: 18px;
}

.home-library-card {
  position: relative;
  display: flex;
  flex-direction: column;
  gap: 10px;
  cursor: pointer;
  border-radius: var(--radius-card);
  outline: none;
  transition: transform 220ms var(--ease-out-expo);
}

.home-library-card.is-menu-open {
  z-index: 12;
}

.home-library-card:focus-visible .home-library-media {
  outline: 3px solid var(--accent);
  outline-offset: 3px;
}

.home-library-media {
  position: relative;
  border-radius: var(--radius-card);
  border: 1px solid var(--stroke-subtle);
  box-shadow: var(--shadow);
  background: var(--surface2);
}

.home-library-media > .library-cover {
  border-radius: calc(var(--radius-card) - 1px);
}

.home-card-menu {
  opacity: 0;
  transition: opacity var(--dur-fast) ease;
}

.home-library-card:hover .home-card-menu,
.home-library-card:focus-within .home-card-menu,
.home-library-card.is-menu-open .home-card-menu {
  opacity: 1;
}

@media (any-pointer: coarse) {
  .home-card-menu {
    opacity: 1;
  }
}

.home-library-info {
  display: flex;
  flex-direction: column;
  gap: 2px;
  padding: 0 2px;
}

.home-library-name {
  font-size: 14px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.shelf-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  margin-bottom: 14px;
}

.shelf-title-group {
  display: flex;
  align-items: baseline;
  gap: 8px;
}

.shelf-title-group h2 {
  margin: 0;
  font-size: 20px;
}

.shelf-more-link {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  font-size: 13px;
  color: var(--text-secondary);
  padding: 4px 6px;
  border-radius: 6px;
  transition: color var(--dur-fast) ease, background-color var(--dur-fast) ease;
}

.shelf-more-link:hover {
  color: var(--accent);
  background: var(--accent-subtle);
}

.shelf-more-link .fluent-icon {
  width: 14px;
  height: 14px;
}

.shelf-viewport {
  position: relative;
}

.shelf-track {
  display: flex;
  gap: 18px;
  overflow-x: auto;
  overflow-y: hidden;
  padding: 4px 2px 10px;
  scroll-snap-type: x proximity;
  scrollbar-width: none;
}

.shelf-track::-webkit-scrollbar {
  display: none;
}

.shelf-card {
  flex: 0 0 164px;
  scroll-snap-align: start;
}

.shelf-arrow {
  position: absolute;
  top: 38%;
  transform: translateY(-50%);
  z-index: 4;
  width: 36px;
  height: 36px;
  padding: 0;
  border-radius: 999px;
  background: var(--acrylic-fallback);
  border: 1px solid var(--stroke-elevation);
  box-shadow: var(--shadow);
  opacity: 0;
  transition: opacity var(--dur-fast) ease, background-color var(--dur-fast) ease;
}

.shelf-arrow-left {
  left: -12px;
}

.shelf-arrow-right {
  right: -12px;
}

.shelf-viewport:hover .shelf-arrow, .shelf-arrow:focus-visible {
  opacity: 1;
}

@media (any-pointer: coarse) {
  .shelf-arrow { opacity: 1; }
}

.home-shelf-skeleton {
  display: grid;
  grid-template-columns: repeat(6, minmax(140px, 1fr));
  gap: 18px;
}

@media (hover: hover) and (pointer: fine) {
  .home-library-card:hover :deep(.library-cover-img.loaded) {
    transform: scale(1.03);
  }
  .home-library-card:hover {
    transform: translateY(-3px);
  }
}

@media (prefers-reduced-motion: reduce) {
  .home-library-card, .shelf-arrow {
    transition-duration: 100ms !important;
  }
  .home-library-card:hover :deep(.library-cover-img.loaded), .home-library-card:hover {
    transform: none !important;
  }
}

@media (max-width: 820px) and (not (any-pointer: coarse)) {
  .shelf-arrow {
    display: none;
  }
}

@media (max-width: 820px) {
  .home-shelf-skeleton {
    grid-template-columns: repeat(3, minmax(120px, 1fr));
  }
}

.home-library-skeleton {
  aspect-ratio: 16 / 9;
  border-radius: var(--radius-card);
}

.home-library-media > .library-job-badge {
  position: absolute;
  right: 10px;
  bottom: 10px;
  display: grid;
  place-items: center;
  width: 44px;
  height: 44px;
  padding: 0;
  border-radius: 50%;
}
</style>
