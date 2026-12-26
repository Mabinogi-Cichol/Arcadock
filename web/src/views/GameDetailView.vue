<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { api, type Detail } from '../api'
import { isAdmin } from '../state/auth'
import { catalog } from '../state/catalog'
import { errorMessage } from '../utils/validation'
import { formatNumber, formatSize } from '../utils/format'
import { gamePath, libraryPath } from '../utils/slug'
import FluentIcon from '../components/FluentIcon.vue'
import GameScrapeDialog from '../components/GameScrapeDialog.vue'
import GameManageDrawer from '../components/GameManageDrawer.vue'
import BaseModal from '../components/BaseModal.vue'

const route = useRoute()
const router = useRouter()
const gameId = computed(() => route.params.gameId as string | undefined)
const game = ref<Detail | null>(null)
const loading = ref(true)
const error = ref('')
const drawer = ref(false)
const scraping = ref(false)
const tagsExpanded = ref(false)
const screenshotIndex = ref<number | null>(null)
const downloadingVolumes = ref(false)
const archiveFormat = computed(() => game.value?.archive_format?.toUpperCase())
const volumeComponents = computed(() => game.value?.source_kind === 'archive'
  ? game.value.components.filter(component => component.kind === 'volume')
  : [])

async function downloadVolumes(downloadUrl: string) {
  if (downloadingVolumes.value) return
  const volumes = volumeComponents.value
  downloadingVolumes.value = true
  const link = document.createElement('a')
  link.hidden = true
  link.download = ''
  document.body.append(link)
  try {
    for (const [index, volume] of volumes.entries()) {
      if (index > 0) await new Promise(resolve => setTimeout(resolve, 275))
      link.href = api.downloadUrl(downloadUrl, volume.name)
      link.click()
    }
  } finally {
    link.remove()
    downloadingVolumes.value = false
  }
}

function moveScreenshot(step: number) {
  if (screenshotIndex.value === null || !game.value?.screenshots.length) return
  screenshotIndex.value = (screenshotIndex.value + step + game.value.screenshots.length) % game.value.screenshots.length
}
watch(screenshotIndex, (index, _, onCleanup) => {
  if (index === null) return
  const onKey = (event: KeyboardEvent) => {
    if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
      event.preventDefault()
      moveScreenshot(event.key === 'ArrowLeft' ? -1 : 1)
    }
  }
  document.addEventListener('keydown', onKey)
  onCleanup(() => document.removeEventListener('keydown', onKey))
})
const visibleTags = computed(() => {
  const tags = game.value?.steam?.tags ?? []
  return tagsExpanded.value ? tags : tags.slice(0, 8)
})
watch(gameId, () => {
  scraping.value = false
  tagsExpanded.value = false
  screenshotIndex.value = null
})
const hint = ref(false)
const logoFailed = ref(false)
const coverFailed = ref(false)
const iconFailed = ref(false)
const stamp = ref(Date.now())
const componentLabels: Record<string, string> = {
  base: '本体',
  dlc: 'DLC',
  patch: '补丁',
  update: '更新',
  translation: '汉化',
  mod: 'Mod',
  hack: 'Mod',
  archive: '原始归档',
  volume: '分卷',
  extras: '附加内容',
  manual: '手册',
  soundtrack: '原声音乐',
  ost: '原声音乐',
}
function pathForLibrary(id: string) {
  return libraryPath(catalog.libraries.find(library => library.id === id) ?? { id })
}

const libraryName = computed(() => {
  const id = game.value?.library_id
  return catalog.libraries.find(library => library.id === id)?.name ?? id
})

let requestId = 0
async function load() {
  const id = gameId.value
  if (!id) return
  const current = ++requestId
  loading.value = true
  error.value = ''
  try {
    const detail = await api.game(id)
    if (current === requestId && id === gameId.value) game.value = detail
  } catch (e) {
    if (current === requestId) error.value = errorMessage(e)
  } finally {
    if (current === requestId) loading.value = false
  }
}

watch(gameId, load, { immediate: true })

watch([game, () => route.fullPath], ([detail]) => {
  if (!detail || detail.id !== gameId.value) return
  const path = gamePath(detail)
  const { from, fromLibrary, ...query } = route.query
  if (route.path !== path || from !== undefined || fromLibrary !== undefined) {
    router.replace({ path, query, hash: route.hash })
  }
})

watch(
  () => [route.query.manage, isAdmin.value] as const,
  ([value, admin]) => {
    if (value === '1' && admin) {
      drawer.value = true
    } else if (!admin) {
      drawer.value = false
    }
  },
  { immediate: true }
)

function updated(next: Detail) {
  game.value = next
  stamp.value = Date.now()
  logoFailed.value = false
  coverFailed.value = false
  iconFailed.value = false
}

function image(url?: string) {
  return url ? `${url}?v=${stamp.value}` : undefined
}

const returnState = computed(() => {
  const history = router.options.history
  return history.location === route.fullPath ? history.state : {}
})

const backTarget = computed(() => {
  const { back, fromLibrary, from } = returnState.value
  if (from === 'home') return '/'
  const libraryId = typeof fromLibrary === 'string' ? fromLibrary : game.value?.library_id
  const path = from === 'all' ? '/all' : libraryId ? pathForLibrary(libraryId) : '/'
  if (typeof back === 'string' && (fromLibrary || from === 'all')) {
    const previous = router.resolve(back)
    if (previous.path === path || (fromLibrary && previous.path === '/all'
      && typeof previous.query.library === 'string')) return previous.fullPath
  }
  return path
})

const backLabel = computed(() => {
  const { fromLibrary, from } = returnState.value
  if (fromLibrary) return '返回游戏库'
  if (from === 'all') return '返回全部游戏'
  if (from === 'home') return '返回主页'
  return '返回游戏库'
})
</script>

<template>
  <div class="detail-page">
    <RouterLink
      :to="backTarget"
      class="back-link"
    >
      <FluentIcon name="back" /> {{ backLabel }}
    </RouterLink>

    <div v-if="loading" class="empty">正在加载游戏…</div>
    <div v-else-if="error" class="empty">
      <h2>无法加载游戏</h2>
      <p>{{ error }}</p>
      <button @click="load">重试</button>
    </div>

    <template v-else-if="game">
      <div
        class="detail-hero"
        :style="
          game.assets.hero
            ? {
                backgroundImage: `linear-gradient(to top, var(--bg-mica) 0%, transparent 100%), linear-gradient(90deg, var(--bg-mica) 0%, transparent 100%), url('${image(game.assets.hero)}')`,
              }
            : {}
        "
      >
        <div class="detail-intro">
          <div class="detail-cover poster">
            <img
              v-if="game.assets.cover_p && !coverFailed"
              :src="image(game.assets.cover_p)"
              :alt="game.title"
              @error="coverFailed = true"
            >
            <div v-else class="poster-placeholder">
              <span class="initial">{{ game.title.slice(0, 1) }}</span>
              <strong>{{ game.title }}</strong>
            </div>
          </div>

          <div class="detail-copy">
            <img
              v-if="game.assets.logo && !logoFailed"
              class="game-logo"
              :src="image(game.assets.logo)"
              :alt="game.title"
              @error="logoFailed = true"
            >
            <h1 v-else>{{ game.title }}</h1>

            <nav v-if="game.category_path.length" class="category-breadcrumb small" aria-label="目录分类路径">
              <RouterLink :to="pathForLibrary(game.library_id)">{{ libraryName }}</RouterLink>
              <template v-for="(segment, index) in game.category_path" :key="index">
                <span aria-hidden="true">/</span>
                <RouterLink :to="{ path: pathForLibrary(game.library_id), query: { category: game.category_path.slice(0, index + 1).join('/') } }">
                  {{ segment }}
                </RouterLink>
              </template>
            </nav>

            <div class="metadata">
              <img
                v-if="game.assets.icon && !iconFailed"
                class="game-icon"
                :src="image(game.assets.icon)"
                alt=""
                @error="iconFailed = true"
              >
              <template v-if="!game.category_path.length">{{ libraryName }} · </template>
              <template v-if="game.version">{{ game.version }} · </template>
              {{ formatSize(game.size_bytes) }}
              · {{ formatNumber(game.file_count) }} 个文件
              <template v-if="volumeComponents.length">· 分卷归档：共 {{ volumeComponents.length }} 卷</template>
              <template v-else-if="game.source_kind === 'archive'">· 归档文件：{{ game.source_file_name || game.folder_name }}</template>
              <template v-else>· 源目录名：{{ game.folder_name }}</template>
            </div>

            <div class="detail-tags">
              <span v-for="t in visibleTags" :key="t" class="chip">{{ t }}</span>
              <button
                v-if="game.steam.tags.length > 8"
                type="button"
                class="chip"
                :aria-expanded="tagsExpanded"
                :aria-label="tagsExpanded ? '收起标签' : `展开其余 ${game.steam.tags.length - 8} 个标签`"
                @click="tagsExpanded = !tagsExpanded"
              >{{ tagsExpanded ? '收起' : `+${game.steam.tags.length - 8}` }}</button>
            </div>

            <div class="actions">
              <button
                v-if="volumeComponents.length"
                type="button"
                class="button primary"
                :disabled="downloadingVolumes"
                @click="downloadVolumes(game.download_url)"
              >
                <FluentIcon name="download" /> 下载全部分卷（共 {{ volumeComponents.length }} 卷）
              </button>
              <a v-else :href="game.download_url" download class="button primary">
                <FluentIcon name="download" />
                <template v-if="game.source_kind === 'archive'">下载归档{{ archiveFormat ? ` (${archiveFormat})` : '' }}</template>
                <template v-else>下载游戏 (ZIP)</template>
              </a>
              <button class="button steam-coming-soon" title="敬请期待" @click="hint = !hint">
                <FluentIcon name="gamepad" /> 一键安装至 Steam
              </button>
              <button v-if="isAdmin" class="button" @click="scraping = true">
                <FluentIcon name="wand" /> 在线刮削
              </button>
              <button v-if="isAdmin" class="button" @click="drawer = true">
                <FluentIcon name="more" /> 预配置与素材管理
              </button>
            </div>

            <Transition name="fade-slide">
              <div v-if="hint" class="hint">
                一键安装将在后续阶段由本地客户端支持。
                <button
                  v-if="isAdmin"
                  class="text-button"
                  @click="drawer = true; hint = false"
                >
                  打开管理面板
                </button>
              </div>
            </Transition>
          </div>
        </div>
      </div>

      <section v-if="game.screenshots.length" class="about">
        <h2>预览图集</h2>
        <div class="gallery">
          <button v-for="(item, index) in game.screenshots" :key="item.id" class="gallery-thumb" :aria-label="`查看预览图 ${index + 1}`" @click="screenshotIndex = index">
            <img :src="image(item.url)" :alt="`预览图 ${index + 1}`" loading="lazy">
          </button>
        </div>
      </section>

      <section v-if="game.components?.length" class="about">
        <h2>包含内容</h2>
        <ul class="component-list" aria-label="组件明细">
          <li v-for="component in game.components" :key="component.name" class="component-row">
            <div class="component-info">
              <strong class="chip">{{ (component.kind && componentLabels[component.kind]) || component.name }}</strong>
              <span v-if="component.kind === 'volume'">{{ component.name }}</span>
              <span class="muted small">
                <template v-if="component.kind !== 'volume'">{{ formatNumber(component.file_count) }} 个文件 · </template>{{ formatSize(component.size_bytes) }}
              </span>
            </div>
            <a
              :href="api.downloadUrl(game.download_url, component.name)"
              :aria-label="`${component.kind === 'volume' ? '下载此卷' : '仅下载此项'}：${component.name}`"
              download
              class="button"
            >
              <FluentIcon name="download" /> {{ component.kind === 'volume' ? '下载此卷' : '仅下载此项' }}
            </a>
          </li>
        </ul>
      </section>

      <section v-if="game.summary" class="about">
        <h2>关于此游戏</h2>
        <p class="summary">{{ game.summary }}</p>
      </section>

      <GameScrapeDialog
        v-if="isAdmin && scraping"
        :key="game.id"
        :game="game"
        @close="scraping = false"
        @applied="updated"
      />
      <BaseModal v-if="screenshotIndex !== null" class="lightbox" @close="screenshotIndex = null">
        <div class="lightbox-header">
          <span>{{ screenshotIndex + 1 }} / {{ game.screenshots.length }}</span>
          <button aria-label="关闭预览" @click="screenshotIndex = null">关闭</button>
        </div>
        <img class="lightbox-image" :src="image(game.screenshots[screenshotIndex].url)" :alt="`预览图 ${screenshotIndex + 1}`">
        <div class="lightbox-controls">
          <button :disabled="game.screenshots.length <= 1" @click="moveScreenshot(-1)">上一张</button>
          <button :disabled="game.screenshots.length <= 1" @click="moveScreenshot(1)">下一张</button>
        </div>
      </BaseModal>
      <GameManageDrawer
        v-if="isAdmin && drawer"
        :game="game"
        :stamp="stamp"
        @close="drawer = false"
        @updated="updated"
      />
    </template>
  </div>
</template>

<style scoped>
.gallery { display: grid; grid-template-columns: repeat(auto-fill, minmax(min(180px, 100%), 1fr)); gap: 12px; }
.gallery-thumb { padding: 0; overflow: hidden; border-radius: 8px; aspect-ratio: 16 / 9; transition: transform .18s ease; }
.gallery-thumb:hover { transform: translateY(-3px); }
.gallery-thumb img { display: block; width: 100%; height: 100%; object-fit: cover; }
.lightbox { width: min(1000px, calc(100vw - 40px)); }
.lightbox-header, .lightbox-controls { display: flex; align-items: center; justify-content: space-between; gap: 12px; }
.lightbox-image { display: block; width: 100%; max-height: 70vh; object-fit: contain; margin: 12px 0; }
.lightbox-controls { justify-content: center; }
@media (prefers-reduced-motion: reduce) { .gallery-thumb { transition: none; } }
.detail-tags {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  margin-bottom: 24px;
}
.detail-page {
  position: relative;
}
.back-link {
  position: absolute;
  z-index: 1;
  top: 26px;
  left: clamp(24px,4vw,64px);
  font-size: 13px; padding: 8px 12px; border-radius: 999px; background: var(--card-fill); border: 1px solid var(--stroke-subtle); color: var(--text-primary);
}
.detail-hero {
  min-height: 530px;
  background: var(--detail-hero-placeholder);
  background-size: cover;
  background-position: center;
}
.detail-intro {
  padding: 150px clamp(24px,4vw,64px) 30px;
  display: flex;
  align-items: end;
  gap: 36px;
}
.detail-cover {
  width: 210px;
  flex: none;
}
.detail-copy {
  min-width: 0;
  padding-bottom: 8px;
}
.detail-copy h1 {
  min-width: 0;
  overflow-wrap: anywhere;
  font-size: 42px;
}
.game-logo {
  max-width: min(360px,100%);
  max-height: 130px;
  object-fit: contain;
  object-position: left bottom;
}
.game-icon {
  width: 22px;
  height: 22px;
  object-fit: contain;
  vertical-align: middle;
  margin-right: 8px;
}
.metadata {
  min-width: 0;
  overflow-wrap: anywhere;
  color: var(--muted);
  font-size: 13px;
  margin: 18px 0;
}
.hint {
  margin-top: 12px;
  font-size: 13px;
  color: var(--muted);
}
.about {
  padding: 30px clamp(24px,4vw,64px);
  max-width: 1000px;
}
.summary {
  white-space: pre-wrap;
  line-height: 1.7;
}
@media(max-width:1023px) {
  .detail-intro {
    padding: 120px 20px 25px;
    gap: 20px;
  }
  .detail-cover {
    width: 30%;
    max-width: 180px;
  }
  .detail-copy h1 {
    font-size: 30px;
  }
  .about {
    padding: 25px 20px;
  }
  .back-link {
    left: 20px;
  }
}
@media(max-width:560px) {
  .detail-intro {
    align-items: start;
    flex-direction: column;
  }
  .detail-cover {
    width: 130px;
  }
  .detail-hero {
    min-height: 0;
  }
  .detail-copy {
    width: 100%;
  }
  .detail-copy .actions .button {
    flex: 1 1 auto;
    white-space: nowrap;
  }
  .detail-copy .actions .primary {
    flex-basis: 100%;
  }
}
.back-link { display: inline-flex; align-items: center; gap: 9px; }
.metadata { font-variant-numeric: tabular-nums; }

.steam-coming-soon { color: var(--muted); }

.category-breadcrumb,
.component-info,
.component-row {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
  overflow-wrap: anywhere;
}

.category-breadcrumb {
  color: var(--muted);
}

.category-breadcrumb a {
  text-decoration: underline;
}

.component-list {
  list-style: none;
  padding: 0;
  margin: 0;
}

.component-row {
  justify-content: space-between;
  padding: 12px 0;
  border-top: 1px solid var(--stroke-subtle);
}
</style>
