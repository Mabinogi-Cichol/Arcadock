<script setup lang="ts">
import { useLibraryActions } from '../composables/useLibraryActions'
import { useGameActions } from '../composables/useGameActions'
import { computed, nextTick, onActivated, onDeactivated, onUnmounted, ref, watch } from 'vue'
import { onBeforeRouteLeave, useRoute, useRouter, type LocationQueryRaw } from 'vue-router'
import { api, type AdminLibrary, type Game } from '../api'
import { gamePlatform } from '../utils/platform'
import { isAdmin } from '../state/auth'
import { activeScrapeJobs, cancelScrapeJob, jobPercent, scanPercent, scanStatusText, tasks } from '../state/tasks'
import { catalog, refreshCatalog } from '../state/catalog'
import { errorMessage } from '../utils/validation'
import { toast } from '../state/toast'
import { formatSize } from '../utils/format'
import { libraryPath } from '../utils/slug'
import FluentIcon from '../components/FluentIcon.vue'
import GameCard from '../components/GameCard.vue'
import LibraryFilterBar from '../components/LibraryFilterBar.vue'
import GameManageDrawer from '../components/GameManageDrawer.vue'
import GameScrapeDialog from '../components/GameScrapeDialog.vue'
import LibraryCover from '../components/LibraryCover.vue'
import LibraryEditorDialog from '../components/LibraryEditorDialog.vue'
import LibraryScrapeDialog from '../components/LibraryScrapeDialog.vue'
import LibraryJobDialog from '../components/LibraryJobDialog.vue'
import LibraryImageDialog from '../components/LibraryImageDialog.vue'
import TaskProgressBar from '../components/TaskProgressBar.vue'

type ViewMode = 'poster' | 'wide' | 'list'
type SortBy = 'title' | 'size' | 'folder' | 'metadata'
type SortDir = 'asc' | 'desc'
type MetaFilter = 'all' | 'complete' | 'pending'

defineOptions({ name: 'LibraryView' })

const VIEW_MODE_KEY = 'arcadock:view-mode'
const SORT_BY_KEY = 'arcadock:sort-by'
const SORT_DIR_KEY = 'arcadock:sort-dir'

function readStorage<T extends string>(key: string, allowed: readonly T[], fallback: T): T {
  try {
    const val = window.localStorage.getItem(key)
    if (val && (allowed as readonly string[]).includes(val)) {
      return val as T
    }
  } catch {
    // 隐私模式或禁用存储时回退默认值
  }
  return fallback
}

function writeStorage(key: string, value: string) {
  try {
    window.localStorage.setItem(key, value)
  } catch {
    // 忽略存储写入异常
  }
}

const route = useRoute()
const router = useRouter()
const libraryActions = useLibraryActions()
const active = ref(false)
const isListRoute = computed(() => route.name === 'library' || route.name === 'all-games')

const games = ref<Game[]>([]),
  hasLoaded = ref(false),
  fetching = ref(false),
  error = ref('')

function queryValue(key: string) {
  const value = route.query[key]
  return typeof value === 'string' ? value : ''
}

function replaceFilters(query: LocationQueryRaw) {
  if (!active.value || !isListRoute.value) return
  return router.replace({ query: { ...route.query, ...query }, hash: route.hash })
}

const searchText = ref('')
watch([active, isListRoute, () => route.query.q], ([visible, list]) => {
  if (visible && list) searchText.value = queryValue('q')
})

const search = computed({
  get: () => searchText.value,
  set: value => {
    searchText.value = value
    void replaceFilters({ q: value || undefined })
  },
})
const tag = computed({
  get: () => queryValue('tag'),
  set: value => { void replaceFilters({ tag: value || undefined }) },
})
const metaFilter = computed<MetaFilter>({
  get: () => {
    const value = queryValue('meta')
    return value === 'complete' || value === 'pending' ? value : 'all'
  },
  set: value => { void replaceFilters({ meta: value === 'all' ? undefined : value }) },
})

const viewMode = ref<ViewMode>(readStorage(VIEW_MODE_KEY, ['poster', 'wide', 'list'] as const, 'poster'))
const sortBy = ref<SortBy>(readStorage(SORT_BY_KEY, ['title', 'size', 'folder', 'metadata'] as const, 'title'))
const sortDir = ref<SortDir>(readStorage(SORT_DIR_KEY, ['asc', 'desc'] as const, 'asc'))

const managingLibrary = ref<AdminLibrary | null>(null)
const showEditor = ref(false)
const imageEditing = ref<AdminLibrary | null>(null)
const loadingManage = ref(false)
const scrapingLibrary = ref<AdminLibrary | null>(null)
const showJob = ref(false)
const tagsExpanded = ref(false)
const tagSearch = ref('')

async function openScanLibrary() {
  const id = currentLibrary.value?.id
  if (!id || !isAdmin.value || loadingManage.value) return
  loadingManage.value = true
  try {
    const { libraries } = await api.adminLibraries()
    if (id !== currentLibrary.value?.id || !isAdmin.value) return
    scrapingLibrary.value = libraries.find(library => library.id === id) ?? null
    if (!scrapingLibrary.value) toast('未找到该游戏库的配置信息')
  } catch {
    toast('无法读取游戏库配置信息')
  } finally {
    loadingManage.value = false
  }
}

const librarySlug = computed(() => route.name === 'library' ? route.params.slug as string : '')
const libraryKey = computed(() => librarySlug.value || (typeof route.query.library === 'string' ? route.query.library : ''))

const currentLibrary = computed(() =>
  catalog.libraries.find(l => l.id === libraryKey.value || l.slug === libraryKey.value)
)
const libraryId = computed(() => currentLibrary.value?.id ?? libraryKey.value)

watch([active, isListRoute, currentLibrary, librarySlug], ([visible, list, library, slug]) => {
  if (visible && list && library?.slug && slug === library.id && slug !== library.slug) {
    router.replace({ path: libraryPath(library), query: route.query, hash: route.hash })
  }
})

const missingLibrary = computed(
  () => !!libraryId.value && catalog.revision > 0 && !currentLibrary.value
)

const title = computed(() => currentLibrary.value?.name || (libraryId.value ? libraryId.value : '全部游戏'))

const totalSizeBytes = computed(() => {
  if (currentLibrary.value) return currentLibrary.value.total_size_bytes
  return games.value.reduce((sum, g) => sum + g.size_bytes, 0)
})

const activeJob = computed(() => activeScrapeJobs.value.find(job => job.library_id === libraryId.value))
const isLibraryBusy = computed(() => Boolean(currentLibrary.value?.scanning || activeJob.value))
const categories = computed(() => {
  const paths = new Map<string, string>()
  for (const game of games.value) {
    let path = ''
    for (const segment of game.category_path) {
      path = path ? `${path}/${segment}` : segment
      const key = path.toLowerCase()
      if (!paths.has(key)) paths.set(key, path)
    }
  }
  return [...paths.values()].sort((a, b) => a.localeCompare(b))
})
const category = computed(() => queryValue('category'))
const categoryKey = computed(() => category.value.toLowerCase())
const selectedCategory = computed(() =>
  categories.value.find(path => path.toLowerCase() === categoryKey.value) ?? category.value
)
const platformFilter = computed(() => queryValue('platform'))
const platformCounts = computed(() => {
  const counts = new Map<string, number>()
  for (const game of games.value) {
    const id = gamePlatform(game)
    counts.set(id, (counts.get(id) ?? 0) + 1)
  }
  return counts
})
const showGamePlatform = computed(() => !libraryId.value
  || (currentLibrary.value?.content_type === 'rom' && !currentLibrary.value.platform))
const showPlatformFilter = computed(() => showGamePlatform.value
  && (platformCounts.value.size >= 2 || platformCounts.value.has('unassigned')))
const hasActiveFilter = computed(
  () => Boolean(search.value.trim() || tag.value || category.value || platformFilter.value || metaFilter.value !== 'all')
)

watch(viewMode, val => writeStorage(VIEW_MODE_KEY, val))
watch(sortBy, val => writeStorage(SORT_BY_KEY, val))
watch(sortDir, val => writeStorage(SORT_DIR_KEY, val))

let requestId = 0
let fetchTimer: number | undefined

function clearFetchTimer() {
  if (fetchTimer !== undefined) {
    window.clearTimeout(fetchTimer)
    fetchTimer = undefined
  }
}

async function load() {
  const current = ++requestId
  clearFetchTimer()
  error.value = ''
  if (hasLoaded.value) {
    fetchTimer = window.setTimeout(() => {
      if (current === requestId) fetching.value = true
    }, 180)
  }
  try {
    const data = await api.games(libraryId.value)
    if (current === requestId) {
      games.value = data.games
    }
  } catch (e) {
    if (current === requestId) {
      error.value = errorMessage(e)
    }
  } finally {
    if (current === requestId) {
      clearFetchTimer()
      fetching.value = false
      hasLoaded.value = true
    }
  }
}

onUnmounted(clearFetchTimer)

let loadedLibrary: string | undefined
let loadedRevision: number | undefined
let savedScroll: { path: string; top: number } | undefined

watch(
  [active, isListRoute, libraryId, () => catalog.revision],
  ([visible, list, nextLibrary, revision]) => {
    if (!visible || !list || (nextLibrary === loadedLibrary && revision === loadedRevision)) return
    if (nextLibrary !== loadedLibrary) {
      showJob.value = false
      tagsExpanded.value = false
      tagSearch.value = ''
    }
    loadedLibrary = nextLibrary
    loadedRevision = revision
    void load()
  }
)

onBeforeRouteLeave((_, from) => {
  gameEditor.value = undefined
  savedScroll = { path: from.fullPath, top: window.scrollY }
})

onActivated(async () => {
  active.value = true
  await nextTick()
  const scroll = savedScroll
  if (scroll?.path !== route.fullPath) return
  requestAnimationFrame(() => {
    if (active.value && scroll.path === route.fullPath) {
      window.scrollTo({ top: scroll.top, behavior: 'instant' })
    }
  })
})

onDeactivated(() => {
  active.value = false
})

const tags = computed(() => {
  const counts = new Map<string, number>()
  games.value.forEach(g =>
    new Set(g.tags).forEach(t => counts.set(t, (counts.get(t) || 0) + 1))
  )
  return [...counts].sort(([a, countA], [b, countB]) => countB - countA || a.localeCompare(b))
})

const visibleTags = computed(() => {
  const term = tagSearch.value.trim().toLocaleLowerCase()
  const visible = tagsExpanded.value
    ? tags.value.filter(([name]) => name.toLocaleLowerCase().includes(term))
    : tags.value.slice(0, 10)
  if (!tag.value || visible.some(([name]) => name === tag.value)) return visible
  const selected = tags.value.find(([name]) => name === tag.value)
  return [selected ?? [tag.value, 0] as const, ...visible]
})

const filtered = computed(() => {
  const q = search.value.trim().toLocaleLowerCase()
  const categoryPrefix = categoryKey.value
  const list = games.value.filter(g => {
    if (platformFilter.value && gamePlatform(g) !== platformFilter.value) return false
    if (categoryPrefix) {
      const path = g.category_path.join('/').toLowerCase()
      if (path !== categoryPrefix && !path.startsWith(`${categoryPrefix}/`)) return false
    }
    if (tag.value && !g.tags.includes(tag.value)) return false
    if (metaFilter.value === 'complete' && !g.has_metadata) return false
    if (metaFilter.value === 'pending' && g.has_metadata) return false
    if (q) {
      const matched = [g.title, g.folder_name, ...g.tags].some(item =>
        item.toLocaleLowerCase().includes(q)
      )
      if (!matched) return false
    }
    return true
  })

  const dir = sortDir.value === 'asc' ? 1 : -1
  return [...list].sort((a, b) => {
    let diff = 0
    if (sortBy.value === 'size') {
      diff = a.size_bytes - b.size_bytes
    } else if (sortBy.value === 'folder') {
      diff = a.folder_name.localeCompare(b.folder_name)
    } else if (sortBy.value === 'metadata') {
      diff = Number(b.has_metadata) - Number(a.has_metadata)
    } else {
      diff = a.title.localeCompare(b.title)
    }
    if (diff === 0) {
      diff = a.title.localeCompare(b.title)
    }
    return diff * dir
  })
})

function setCategory(value: string) {
  return replaceFilters({ category: value || undefined })
}

function clearFilters() {
  searchText.value = ''
  return replaceFilters({ q: undefined, tag: undefined, meta: undefined, category: undefined, platform: undefined })
}

function libraryNameOf(id: string) {
  return catalog.libraries.find(l => l.id === id)?.name
}

const { gameEditor, assetStamps, openScrape, openManage, onGameUpdated } = useGameActions(games)

async function openManageLibrary() {
  if (!currentLibrary.value || loadingManage.value) return
  loadingManage.value = true
  try {
    const data = await api.adminLibraries()
    const found = data.libraries.find(l => l.id === currentLibrary.value?.id)
    if (!found) {
      toast('未找到该游戏库的管理信息')
      return
    }
    managingLibrary.value = found
    if (data.config_writable) {
      showEditor.value = true
    } else {
      imageEditing.value = found
    }
  } catch (e) {
    toast(`加载管理信息失败：${errorMessage(e)}`)
  } finally {
    loadingManage.value = false
  }
}

function openImageFromEditor() {
  if (!managingLibrary.value) return
  showEditor.value = false
  imageEditing.value = managingLibrary.value
}

async function onLibrarySaved() {
  const id = managingLibrary.value?.id
  const viewingEditedLibrary = id === currentLibrary.value?.id
  const path = route.path
  showEditor.value = false
  managingLibrary.value = null
  try {
    await refreshCatalog()
    const library = catalog.libraries.find(lib => lib.id === id)
    if (library && viewingEditedLibrary && librarySlug.value && route.path === path) {
      const nextPath = libraryPath(library)
      if (nextPath !== path) await router.replace({ path: nextPath, query: route.query, hash: route.hash })
    }
    toast('游戏库设置已保存')
  } catch (e) {
    toast(`刷新失败：${errorMessage(e)}`)
  }
}

const onCoverUpdated = (url: string | null) => libraryActions.coverUpdated(imageEditing, url)
</script>

<template>
  <div class="page library-page">
    <section v-if="currentLibrary" class="library-banner">
      <div class="library-banner-bg" aria-hidden="true">
        <LibraryCover
          :library-id="currentLibrary.id"
          :name="currentLibrary.name"
          :cover-url="currentLibrary.cover_url"
          :key="JSON.stringify(currentLibrary.preview_covers)"
          :preview-covers="currentLibrary.preview_covers"
        />
      </div>
      <div class="library-banner-scrim" aria-hidden="true"></div>

      <div class="library-banner-content">
        <div class="library-banner-info">
          <h1>{{ currentLibrary.name }}</h1>
          <p class="library-banner-meta">
            <span>{{ currentLibrary.game_count }} 款游戏</span>
            <span>·</span>
            <span>{{ formatSize(totalSizeBytes) }}</span>
          </p>
        </div>

        <div v-if="isAdmin" class="library-banner-actions">
          <button
            type="button"
            :disabled="isLibraryBusy || loadingManage"
            @click="openScanLibrary"
          >
            <FluentIcon name="refresh" :class="{ spinning: isLibraryBusy }" />
            <span>扫描此库</span>
          </button>
          <button
            type="button"
            :disabled="loadingManage"
            @click="openManageLibrary"
          >
            <FluentIcon name="settings" />
            <span>管理此库</span>
          </button>
        </div>

        <div v-if="isLibraryBusy" class="library-banner-task">
          <div class="task-progress-row small">
            <span role="status">
              <template v-if="currentLibrary.scanning">{{ scanStatusText(currentLibrary) }}</template>
              <template v-else-if="activeJob">
                {{ activeJob.status === 'queued' ? '等待刮削' : '正在刮削元数据' }} · {{ activeJob.processed }} / {{ activeJob.total }} ({{ jobPercent(activeJob) }}%)
              </template>
            </span>
            <div v-if="activeJob && isAdmin" class="task-progress-actions">
              <button type="button" class="text-button" @click="showJob = true">明细</button>
              <button
                type="button"
                class="text-button"
                :disabled="tasks.cancellingJobs.includes(activeJob.id)"
                @click="cancelScrapeJob(activeJob)"
              >{{ tasks.cancellingJobs.includes(activeJob.id) ? '取消中…' : '取消' }}</button>
            </div>
          </div>
          <TaskProgressBar
            v-if="currentLibrary.scanning"
            :value="scanPercent(currentLibrary) !== undefined ? currentLibrary.scan_progress?.processed : undefined"
            :max="scanPercent(currentLibrary) !== undefined ? currentLibrary.scan_progress?.total : undefined"
            label="目录扫描进度"
          />
          <TaskProgressBar
            v-else-if="activeJob"
            :value="activeJob.processed"
            :max="activeJob.total || 1"
            label="刮削进度"
          />
        </div>
      </div>
    </section>

    <header v-else class="page-heading library-simple-heading">
      <div>
        <h1>
          {{ title }}
          <span class="count">
            {{ hasActiveFilter ? `${filtered.length} / ${games.length}` : games.length }}
          </span>
        </h1>
      </div>
    </header>

    <LibraryFilterBar
      v-model:search="search" v-model:tag="tag" v-model:meta-filter="metaFilter"
      v-model:sort-by="sortBy" v-model:sort-dir="sortDir" v-model:view-mode="viewMode"
      v-model:tags-expanded="tagsExpanded" v-model:tag-search="tagSearch"
      :categories="categories" :selected-category="selectedCategory" :category="category"
      :show-platform-filter="showPlatformFilter" :platform-filter="platformFilter" :platform-counts="platformCounts"
      :game-count="games.length" :tags="tags" :visible-tags="visibleTags" :has-active-filter="hasActiveFilter"
      @category="setCategory" @platform="value => replaceFilters({ platform: value || undefined })" @clear="clearFilters"
    />

    <div v-if="missingLibrary" class="empty">
      <h2>该游戏库不存在或已移除</h2>
      <RouterLink to="/all" class="button">查看全部游戏</RouterLink>
    </div>

    <div v-else-if="!hasLoaded" class="game-grid">
      <div v-for="i in 8" :key="i" class="skeleton"></div>
    </div>

    <div v-else-if="error" class="empty">
      <h2>无法加载游戏</h2>
      <p>{{ error }}</p>
      <button @click="load">重试</button>
    </div>

    <div v-else-if="!games.length" class="empty">
      <div class="empty-icon">
        <FluentIcon name="all" />
      </div>
      <h2>{{ route.name === 'all-games' && !catalog.libraries.length ? '暂无可访问的游戏库' : '这里还没有游戏' }}</h2>
      <template v-if="route.name === 'all-games'">
        <p v-if="!catalog.libraries.length">
          {{ isAdmin ? '尚未配置任何游戏库，请前往控制台创建。' : '当前账号尚未分配游戏库权限，请联系管理员处理。' }}
        </p>
        <p v-else>
          {{ isAdmin ? '游戏库为空，或尚未完成扫描。可前往控制台扫描游戏库。' : '可访问的游戏库中暂无游戏。' }}
        </p>
        <RouterLink v-if="isAdmin" :to="{ path: '/console', query: { tab: 'libraries' } }" class="button primary">
          前往游戏库管理
        </RouterLink>
      </template>
      <p v-else>游戏库为空，或尚未完成扫描。</p>
      <button
        v-if="isAdmin && currentLibrary"
        type="button"
        class="primary"
        :disabled="isLibraryBusy || loadingManage"
        @click="openScanLibrary"
      >
        <FluentIcon name="refresh" :class="{ spinning: isLibraryBusy }" />
        <span>扫描此库</span>
      </button>
    </div>

    <div v-else-if="!filtered.length" class="empty">
      <h2>没有找到匹配的游戏</h2>
      <p>尝试调整搜索关键词或筛选条件。</p>
      <button type="button" @click="clearFilters">清空筛选</button>
    </div>

    <div
      v-else
      :class="[
        viewMode === 'list' ? 'game-list' : viewMode === 'wide' ? 'game-grid-wide' : 'game-grid',
        { 'is-fetching': fetching },
      ]"
    >
      <GameCard
        v-for="game in filtered"
        :key="game.id"
        :game="game"
        :variant="viewMode"
        :show-platform="showGamePlatform"
        :library-name="!libraryId ? libraryNameOf(game.library_id) : undefined"
        :from-library="libraryId || undefined"
        :from="!libraryId ? 'all' : undefined"
        :asset-stamp="assetStamps[game.id]"
        @scrape="openScrape"
        @manage="openManage"
      />
    </div>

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
      v-if="isAdmin && scrapingLibrary && scrapingLibrary.id === libraryId"
      :library="scrapingLibrary"
      @close="scrapingLibrary = null"
    />

    <LibraryJobDialog v-if="isAdmin && showJob && currentLibrary" :library="currentLibrary" @close="showJob = false" />

    <LibraryEditorDialog
      v-if="showEditor && managingLibrary"
      :library="managingLibrary"
      @close="showEditor = false; managingLibrary = null"
      @saved="onLibrarySaved"
      @edit-image="openImageFromEditor"
    />

    <LibraryImageDialog
      v-if="imageEditing"
      :library="imageEditing"
      @close="imageEditing = null"
      @updated="onCoverUpdated"
    />
  </div>
</template>

<style scoped>
.game-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill,minmax(160px,1fr));
  gap: 30px 20px;
}
@media(max-width:1023px) {
  .game-grid {
    grid-template-columns: repeat(2,minmax(0,1fr));
    gap: 24px 14px;
  }
}
.library-banner {
  position: relative;
  border-radius: 16px;
  overflow: hidden;
  margin-bottom: 24px;
  min-height: 164px;
  border: 1px solid var(--stroke-subtle);
  display: flex;
  align-items: flex-end;
  isolation: isolate; margin-top: 48px;
}

.library-banner-bg {
  position: absolute;
  inset: -16px;
  z-index: 0;
  filter: blur(22px) saturate(1.15);
  opacity: 0.52;
  transform: scale(1.06);
}

.library-banner-bg .library-cover {
  height: 100%;
  aspect-ratio: auto;
}

.library-banner-scrim {
  position: absolute;
  inset: 0;
  z-index: 1;
  background: var(--library-banner-scrim);
}

.library-banner-content {
  position: relative;
  z-index: 2;
  width: 100%;
  padding: 26px 28px;
  display: flex;
  align-items: flex-end;
  justify-content: space-between;
  gap: 20px;
  flex-wrap: wrap;
}

.library-banner-info h1 {
  font-size: clamp(26px, 3vw, 34px);
}

.library-banner-meta {
  margin: 8px 0 0;
  display: flex;
  align-items: center;
  gap: 8px;
  color: var(--text-secondary);
  font-size: 14px;
}

.library-banner-actions {
  display: flex;
  align-items: center;
  gap: 10px;
}

.library-simple-heading {
  margin-bottom: 20px;
}
.game-grid-wide {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(260px, 1fr));
  gap: 24px 20px;
  transition: opacity var(--dur-fast) ease;
}

.game-grid-wide.is-fetching, .game-list.is-fetching {
  opacity: 0.72;
}

.game-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
  transition: opacity var(--dur-fast) ease;
}

@media (max-width: 560px) {
  .library-banner-content {
    padding: 20px;
  }
}

.library-banner-task {
  flex: 0 0 100%;
  display: grid;
  gap: 6px;
}

</style>
