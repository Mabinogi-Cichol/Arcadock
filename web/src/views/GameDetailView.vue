<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { api, type Detail, type Slot } from '../api'
import { platforms } from '../state/meta'
import { platformName } from '../utils/platform'
import { isAdmin } from '../state/auth'
import { catalog } from '../state/catalog'
import { errorMessage } from '../utils/validation'
import { toast } from '../state/toast'
import { buildLaunchOptions } from '../utils/steam'
import { copyText, formatNumber, formatSize } from '../utils/format'
import { gamePath, libraryPath } from '../utils/slug'
import { useContextMenu } from '../composables/useContextMenu'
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
const downloadingBatch = ref(false)
const triggeredComponents = ref(new Set<string>())
const showDownloadHelp = ref(false)
const steamModal = ref(false)
const downloadMenu = ref<HTMLElement | null>(null)
const { openMenu, close: closeDownloadMenu, toggle: toggleDownloadMenu } = useContextMenu<string>(target =>
  downloadMenu.value?.contains(target) ?? false)
const isRomGame = computed(() => game.value?.source_kind === 'rom'
  || (Boolean(game.value?.platform) && game.value?.platform !== 'pc'))
const romFormat = computed(() => game.value?.rom_format?.toUpperCase())
const romComponents = computed(() => game.value?.source_kind === 'rom' ? game.value.components : [])
const hasDiscs = computed(() => romComponents.value.some(component => component.kind === 'disc'))
const archiveFormat = computed(() => game.value?.archive_format?.toUpperCase())
const volumeComponents = computed(() => game.value?.source_kind === 'archive'
  ? game.value.components.filter(component => component.kind === 'volume')
  : [])

const batchComponents = computed(() => romComponents.value.length ? romComponents.value : volumeComponents.value)
const hasSelectableComponents = computed(() => romComponents.value.length > 0 || volumeComponents.value.length > 0
  || (game.value?.components.length ?? 0) > 1
  || (game.value?.components.length === 1 && game.value.components[0].kind !== 'base'))
const selectionLabel = computed(() => romComponents.value.length ? '选择碟片' : volumeComponents.value.length ? '选择分卷' : '选择组件')
function openDownloads() {
  openMenu.value = 'downloads'
  downloadMenu.value?.scrollIntoView({ block: 'center' })
}
const batchLabel = computed(() => {
  const count = batchComponents.value.length
  if (hasDiscs.value) return `下载全部碟片（共 ${count} 项）`
  if (romComponents.value.length) return `下载全部文件（共 ${count} 个）`
  return `下载全部分卷（共 ${count} 卷）`
})

const steamFields = computed(() => {
  if (!game.value || isRomGame.value) return []
  const { launch, steam, source_kind } = game.value
  return [
    {
      label: '启动程序路径',
      value: launch.exe ?? '',
      help: source_kind === 'archive' ? '解压归档后按此相对路径添加非 Steam 游戏' : '',
    },
    { label: '工作目录', value: launch.working_dir },
    { label: '推荐兼容层 (Proton)', value: steam.proton.tool ?? '' },
    { label: '启动选项 (LaunchOptions)', value: buildLaunchOptions(launch, steam.proton) },
  ].filter(field => field.value.trim())
})

const steamAssetLabels: Record<Slot, string> = {
  cover_p: '竖版海报',
  cover_wide: '横版封面',
  hero: '顶部英雄图',
  logo: '透明徽标',
  icon: '图标',
}
const steamAssets = computed(() =>
  (Object.keys(steamAssetLabels) as Slot[])
    .map(slot => ({ label: steamAssetLabels[slot], url: game.value?.assets[slot] }))
    .filter(asset => asset.url)
)

async function copySteamField(value: string) {
  try {
    await copyText(value)
    toast('已复制')
  } catch (e) {
    toast(errorMessage(e))
  }
}

async function downloadBatch(downloadUrl: string) {
  if (downloadingBatch.value) return
  const components = batchComponents.value
  const triggered = triggeredComponents.value
  downloadingBatch.value = true
  showDownloadHelp.value = true
  const link = document.createElement('a')
  link.hidden = true
  link.download = ''
  document.body.append(link)
  try {
    for (const [index, component] of components.entries()) {
      if (index > 0) await new Promise(resolve => setTimeout(resolve, 275))
      link.href = api.downloadUrl(downloadUrl, component.name)
      link.click()
      triggered.add(component.name)
    }
  } finally {
    link.remove()
    downloadingBatch.value = false
  }
}

async function copyBatchLinks(downloadUrl: string) {
  const links = batchComponents.value.map(component =>
    new URL(api.downloadUrl(downloadUrl, component.name), document.baseURI).href)
  try {
    await copyText(links.join('\n'))
    toast(romComponents.value.length ? '已复制全部直链' : '已复制全部分卷直链')
  } catch (e) {
    toast(errorMessage(e))
  }
}

function componentDownloadLabel(component: Detail['components'][number]) {
  if (triggeredComponents.value.has(component.name)) return '重新下载'
  return component.kind === 'volume' ? '下载此卷' : '仅下载此项'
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
  triggeredComponents.value = new Set()
  showDownloadHelp.value = false
  steamModal.value = false
  closeDownloadMenu()
})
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
  playlist: '多碟清单',
  cue: '光盘索引',
  disc: '碟片',
  track: '数据/音轨',
  rom_part: 'ROM 组件',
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
    const target = { path, query, hash: route.hash }
    router.replace({
      ...target,
      // Vue Router merges custom state over its own URL bookkeeping.
      state: { ...window.history.state, current: router.resolve(target).fullPath, replaced: true },
    })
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

function closeDrawer() {
  drawer.value = false
  const { manage, ...query } = route.query
  if (manage !== '1') return
  const target = { path: route.path, query, hash: route.hash }
  void router.replace({
    ...target,
    state: { ...window.history.state, current: router.resolve(target).fullPath, replaced: true },
  })
}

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

const historyBack = computed(() => {
  const { back } = returnState.value
  if (typeof back === 'string' && back.startsWith('/') && !/^\/(?:[/\\]|login|setup)/.test(back)) {
    return back
  }
})

const backTarget = computed(() => {
  if (historyBack.value) return historyBack.value
  const { fromLibrary, from } = returnState.value
  if (from === 'home') return '/'
  if (from === 'all') return '/all'
  const libraryId = typeof fromLibrary === 'string' ? fromLibrary : game.value?.library_id
  return libraryId ? pathForLibrary(libraryId) : '/'
})

const backLabel = computed(() => {
  const { fromLibrary, from } = returnState.value
  if (historyBack.value?.startsWith('/console')) return '返回控制台'
  if (fromLibrary) return '返回游戏库'
  if (from === 'all') return '返回全部游戏'
  if (from === 'home') return '返回主页'
  return '返回游戏库'
})

function goBack(event: MouseEvent) {
  if (event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return
  event.preventDefault()
  if (historyBack.value) router.back()
  else void router.push(backTarget.value)
}
</script>

<template>
  <div class="detail-page">
    <a :href="backTarget" class="back-link" @click="goBack">
      <FluentIcon name="back" /> {{ backLabel }}
    </a>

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
            <h1 v-else :title="game.title">{{ game.title }}</h1>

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
              <template v-if="game.version">{{ game.version }} · </template>
              {{ formatSize(game.size_bytes) }}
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
                v-if="batchComponents.length"
                type="button"
                class="button primary"
                :disabled="downloadingBatch"
                @click="downloadBatch(game.download_url)"
              >
                <FluentIcon name="download" /> {{ batchLabel }}
              </button>
              <a v-else :href="game.download_url" download class="button primary">
                <FluentIcon name="download" />
                <template v-if="game.source_kind === 'archive'">下载归档{{ archiveFormat ? ` (${archiveFormat})` : '' }}</template>
                <template v-else-if="game.source_kind === 'rom'">下载 ROM{{ romFormat ? ` (${romFormat})` : '' }}</template>
                <template v-else>下载游戏 (ZIP)</template>
              </a>
              <div v-if="hasSelectableComponents" ref="downloadMenu" class="download-menu">
                <button type="button" :aria-expanded="openMenu !== null" aria-controls="download-options" @click="toggleDownloadMenu('downloads')">
                  {{ selectionLabel }} ▾
                </button>
                <div v-if="openMenu" id="download-options" class="download-panel">
                  <div class="download-panel-header">
                    <strong>共 {{ game.components.length }} 项 · {{ formatSize(game.size_bytes) }}</strong>
                    <button v-if="batchComponents.length" type="button" @click="copyBatchLinks(game.download_url)">
                      <FluentIcon name="copy" /> 复制全部直链
                    </button>
                  </div>
                  <p v-if="showDownloadHelp" class="hint" role="status">若浏览器拦截了后续下载，请允许此站点下载多个文件，再点击相应项的「重新下载」。</p>
                  <ul class="component-list" aria-label="组件明细">
                    <li v-for="component in game.components" :key="component.name" class="component-row">
                      <div class="component-info">
                        <strong class="chip">{{ (component.kind && componentLabels[component.kind]) || component.name }}</strong>
                        <span>{{ component.name }}</span>
                        <span class="muted small"><template v-if="component.kind !== 'volume'">{{ formatNumber(component.file_count) }} 个文件 · </template>{{ formatSize(component.size_bytes) }}</span>
                        <span v-if="triggeredComponents.has(component.name)" class="chip success">已触发</span>
                      </div>
                      <a :href="api.downloadUrl(game.download_url, component.name)" :aria-label="`${componentDownloadLabel(component)}：${component.name}`" download class="button" @click="triggeredComponents.add(component.name)">
                        <FluentIcon name="download" /> {{ componentDownloadLabel(component) }}
                      </a>
                    </li>
                  </ul>
                </div>
              </div>
              <button v-if="!isRomGame" type="button" class="button steam-coming-soon" @click="steamModal = true">
                <FluentIcon name="gamepad" /> 一键安装至 Steam <span class="chip small" aria-hidden="true">即将推出</span>
              </button>
              <button v-if="isAdmin" class="button" @click="scraping = true">
                <FluentIcon name="wand" /> 在线刮削
              </button>
              <button v-if="isAdmin" class="button" @click="drawer = true">
                <FluentIcon name="more" /> 预配置与素材管理
              </button>
            </div>

            <p v-if="showDownloadHelp" class="hint" role="status">
              <template v-if="romComponents.length">若浏览器拦截了后续下载，请允许此站点下载多个文件，再点相应组件的「重新下载」。</template>
              <template v-else>若浏览器拦截了后续分卷，请点击地址栏旁的下载拦截图标，允许此站点下载多个文件，再点相应分卷的「重新下载」。</template>
            </p>

          </div>
        </div>
      </div>

      <div class="detail-body">
        <section v-if="game.screenshots.length" class="gallery-section">
          <h2>预览图集</h2>
          <div class="gallery">
            <button v-for="(item, index) in game.screenshots" :key="item.id" class="gallery-thumb" :aria-label="`查看预览图 ${index + 1}`" @click="screenshotIndex = index">
              <img :src="image(item.url)" :alt="`预览图 ${index + 1}`" loading="lazy">
            </button>
          </div>
        </section>
        <div class="detail-content" :class="{ 'no-summary': !game.summary }">
          <section v-if="game.summary" class="about">
            <h2>关于此游戏</h2>
            <p class="summary">{{ game.summary }}</p>
          </section>
          <section class="info-card" aria-label="游戏信息">
            <h2>游戏信息</h2>
            <dl class="info-grid">
              <div><dt>游戏库</dt><dd>{{ libraryName }}</dd></div>
              <div v-if="game.category_path.length"><dt>目录分类路径</dt><dd>{{ game.category_path.join(' / ') }}</dd></div>
              <div v-if="game.platform"><dt>平台</dt><dd>{{ platformName(platforms, game.platform) }}</dd></div>
              <div v-if="game.version"><dt>版本</dt><dd>{{ game.version }}</dd></div>
              <div><dt>总大小</dt><dd>{{ formatSize(game.size_bytes) }}</dd></div>
              <div><dt>{{ volumeComponents.length ? '分卷数' : hasDiscs ? '碟片数' : '文件数' }}</dt><dd>{{ volumeComponents.length || (hasDiscs ? romComponents.filter(component => component.kind === 'disc').length : formatNumber(game.file_count)) }}</dd></div>
              <div><dt>来源类型</dt><dd>{{ game.source_kind === 'archive' ? '归档' : game.source_kind === 'rom' ? 'ROM' : '目录' }}</dd></div>
              <div><dt>{{ game.source_kind === 'directory' ? '源目录名' : '源文件名' }}</dt><dd>{{ game.source_file_name || game.folder_name }}</dd></div>
              <div v-if="hasSelectableComponents"><dt>包含内容</dt><dd>{{ game.components.length }} 项 <button type="button" @click="openDownloads">查看下载选项</button></dd></div>
            </dl>
            <button v-if="isRomGame && steamAssets.length" type="button" @click="steamModal = true">下载封面与艺术图</button>
          </section>
        </div>
      </div>

      <BaseModal v-if="steamModal" :aria-label="isRomGame ? '封面与艺术图素材' : 'Steam 入库辅助'" @close="steamModal = false">
        <div class="modal-heading">
          <h2>{{ isRomGame ? '封面与艺术图素材' : 'Steam 入库辅助' }}</h2>
          <button type="button" aria-label="关闭弹窗" @click="steamModal = false">关闭</button>
        </div>
        <p v-if="!isRomGame">一键自动下载、添加 Steam 启动项与设置艺术图即将由轻量本地助手支持；当前可直接使用下方配置与封面手动入库。</p>
        <dl v-if="steamFields.length" class="steam-fields">
          <div v-for="field in steamFields" :key="field.label" class="steam-field">
            <dt class="muted small">{{ field.label }}</dt>
            <dd><code>{{ field.value }}</code></dd>
            <dd v-if="field.help" class="muted small">{{ field.help }}</dd>
            <dd class="steam-field-action">
              <button type="button" :aria-label="`复制${field.label}`" @click="copySteamField(field.value)"><FluentIcon name="copy" /> 复制</button>
            </dd>
          </div>
        </dl>
        <div v-if="steamAssets.length" class="actions">
          <a v-for="asset in steamAssets" :key="asset.label" :href="image(asset.url)" download class="button"><FluentIcon name="download" /> {{ asset.label }}</a>
        </div>
        <div v-if="isAdmin" class="actions">
          <button type="button" @click="steamModal = false; drawer = true">预配置与素材管理</button>
        </div>
      </BaseModal>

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
        @close="closeDrawer"
        @updated="updated"
      />
    </template>
  </div>
</template>

<style scoped>
.gallery { display: grid; grid-template-columns: repeat(auto-fill, minmax(min(240px, 100%), 1fr)); gap: 14px; }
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
  display: -webkit-box;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 3;
  overflow: hidden;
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
.detail-body { width: 100%; padding: 30px clamp(24px, 4vw, 64px); }
.gallery-section { margin-bottom: 30px; }
.detail-content { display: grid; grid-template-columns: minmax(0, 1fr) minmax(280px, 360px); gap: clamp(28px, 3vw, 48px); align-items: start; }
.detail-content.no-summary { grid-template-columns: minmax(0, 1fr); }
.info-card { min-width: 0; padding: 20px; background: var(--card-fill); border: 1px solid var(--stroke-subtle); border-radius: 12px; }
.info-grid { display: grid; gap: 16px; margin: 0 0 16px; }
.no-summary .info-grid { grid-template-columns: repeat(auto-fit, minmax(min(180px, 100%), 1fr)); }
.info-grid dt { color: var(--muted); font-size: 13px; }
.info-grid dd { margin: 4px 0 0; overflow-wrap: anywhere; }
.modal-heading { display: flex; justify-content: space-between; align-items: center; gap: 12px; }
.download-menu { position: relative; }
.download-panel { position: absolute; z-index: 15; top: calc(100% + 8px); left: 0; width: min(460px, calc(100vw - 40px)); max-height: min(60vh, 500px); overflow-y: auto; padding: 16px; background: var(--acrylic-fallback); border: 1px solid var(--stroke-subtle); border-radius: 12px; box-shadow: 0 12px 32px rgba(0, 0, 0, 0.35); }
.download-panel-header { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 8px; }
@media (max-width: 1099px) { .detail-content { grid-template-columns: minmax(0, 1fr); } }
.summary {
  white-space: pre-wrap;
  line-height: 1.75;
}
@media(max-width:1023px) {
  .detail-copy { position: relative; }
  .download-menu { position: static; }
  .download-panel { left: 0; width: min(460px, 100%); }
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
  .detail-body { padding: 25px 20px; }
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
  .detail-copy .actions .download-menu {
    flex: 1 1 100%;
  }
  .detail-copy .actions .download-menu > button {
    width: 100%;
    justify-content: center;
  }
}
.back-link { display: inline-flex; align-items: center; gap: 9px; }
.metadata { font-variant-numeric: tabular-nums; }

.steam-coming-soon { color: var(--muted); }

.steam-fields { display: grid; gap: 10px; margin: 0 0 16px; }
.steam-field {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  align-items: center;
  gap: 3px 12px;
  padding: 10px 12px;
  border: 1px solid var(--stroke-subtle);
  border-radius: 8px;
}
.steam-field dd { grid-column: 1; margin: 0; overflow-wrap: anywhere; }
.steam-field .steam-field-action { grid-column: 2; grid-row: 1 / span 2; }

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
