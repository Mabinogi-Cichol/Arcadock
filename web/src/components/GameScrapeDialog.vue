<script setup lang="ts">
import BaseModal from './BaseModal.vue'
import { computed, nextTick, onMounted, onUnmounted, ref } from 'vue'
import {
  api, scrapeModeLabels, type Detail, type ScrapeApplyResult,
  type ScrapeAutoResult, type ScrapeCandidate, type ScrapeMode,
} from '../api'
import { loadServiceMeta, serviceMeta } from '../state/meta'
import { refreshCatalog } from '../state/catalog'
import { toast } from '../state/toast'
import FluentIcon from './FluentIcon.vue'

const props = defineProps<{ game: Detail }>()
const emit = defineEmits<{ close: []; applied: [game: Detail] }>()

const body = ref<HTMLElement>()
const applyButton = ref<HTMLButtonElement>()
const fallbackPlugins = ref<{ id: string; name: string; enabled: boolean }[]>([])
const plugins = computed(() => (serviceMeta.value?.plugins ?? fallbackPlugins.value).filter(plugin => plugin.enabled))
const query = ref('')
const mode = ref<ScrapeMode>('fill_missing')
const searchResult = ref<Awaited<ReturnType<typeof api.scrapeSearch>> | null>(null)
const sourceFilter = ref('')
const failedPosters = ref(new Set<string>())
const selected = ref<ScrapeCandidate | null>(null)
const result = ref<ScrapeApplyResult | ScrapeAutoResult | null>(null)
const busy = ref<'load' | 'search' | 'apply' | 'auto' | null>('load')
const error = ref('')
const errorPluginId = ref<string>()
const autoLabels = { succeeded: '匹配成功', unmatched: '未匹配', failed: '刮削失败' }
const resultLabels: Record<string, string> = {
  title: '标题',
  sort_title: '排序标题',
  original_title: '原始标题',
  summary: '简介',
  version: '版本',
  release_date: '发行日期',
  developers: '开发商',
  publishers: '发行商',
  'steam.tags': '标签',
  external_ids: '外部 ID',
  cover_p: '竖版海报',
  cover_wide: '横版封面',
  hero: '顶部英雄图',
  logo: '透明徽标',
  icon: '图标',
  screenshots: '预览图',
}

function resultLabel(text: string) {
  return text.replace(/\b(?:external_ids(?:\.[\w-]+)?|steam\.tags|\w+)\b/g, key => {
    if (key.startsWith('external_ids.')) return `外部 ID（${pluginName(key.slice('external_ids.'.length))}）`
    return Object.hasOwn(resultLabels, key) ? resultLabels[key] : key
  })
}

const sources = computed(() => {
  const counts = new Map<string, { name: string; count: number }>()
  for (const { plugin_id, plugin_name } of searchResult.value?.candidates ?? []) {
    const source = counts.get(plugin_id)
    if (source) source.count++
    else counts.set(plugin_id, { name: plugin_name, count: 1 })
  }
  return [...counts]
})
const visibleCandidates = computed(() => {
  const candidates = searchResult.value?.candidates ?? []
  return sourceFilter.value ? candidates.filter(candidate => candidate.plugin_id === sourceFilter.value) : candidates
})

function candidateKey(candidate: ScrapeCandidate) {
  return JSON.stringify([candidate.plugin_id, candidate.id])
}

function filterBy(id: string) {
  sourceFilter.value = id
  body.value?.scrollTo(0, 0)
  if (id && selected.value?.plugin_id !== id) selected.value = null
}

function pluginName(id: string) {
  return plugins.value.find(plugin => plugin.id === id)?.name ?? id
}

function pluginConfigPath(id?: string) {
  return id ? `/console/plugins/${encodeURIComponent(id)}` : '/console?tab=plugins'
}

let mounted = true
onUnmounted(() => { mounted = false })

onMounted(async () => {
  try {
    const [meta, libraries] = await Promise.all([loadServiceMeta(), api.adminLibraries()])
    if (!meta) {
      const { plugins } = await api.getPlugins()
      fallbackPlugins.value = plugins.map(({ manifest, settings }) => ({
        id: manifest.id, name: manifest.name, enabled: settings.enabled,
      }))
    }
    const config = libraries.libraries.find(library => library.id === props.game.library_id)?.scraper
    if (config) mode.value = config.default_mode
  } catch {
    error.value = '无法读取刮削配置，请关闭弹窗后重试。'
  } finally {
    busy.value = null
  }
  if (!error.value && mounted) await search(true)
})

function close() {
  if (busy.value === 'apply' || busy.value === 'auto') return
  emit('close')
}

async function search(initial = false) {
  if (busy.value) return
  searchResult.value = null
  sourceFilter.value = ''
  failedPosters.value.clear()
  selected.value = null
  result.value = null
  error.value = ''
  errorPluginId.value = undefined
  busy.value = 'search'
  try {
    searchResult.value = await api.scrapeSearch(props.game.id, {
      query: query.value.trim() || undefined,
    })
    if (initial && !query.value.trim()) query.value = searchResult.value.query
  } catch {
    error.value = '搜索失败，请检查插件配置与网络连接。'
  } finally {
    busy.value = null
  }
}

async function apply(candidate?: ScrapeCandidate) {
  if (busy.value) return
  busy.value = candidate ? 'apply' : 'auto'
  error.value = ''
  errorPluginId.value = undefined
  result.value = null
  try {
    const next = candidate
      ? await api.scrapeApply(props.game.id, { plugin_id: candidate.plugin_id, external_id: candidate.id, mode: mode.value })
      : await api.scrapeAuto(props.game.id, { mode: mode.value })
    result.value = next
    if (next.game) {
      emit('applied', next.game)
      void refreshCatalog().catch(() => toast('刮削结果已保存，游戏库摘要刷新失败。'))
      if (!next.warnings.length && (!('status' in next) || next.status === 'succeeded')) {
        toast('刮削结果已保存')
        emit('close')
      }
    }
  } catch {
    error.value = '刮削失败，请检查插件配置与网络连接。'
    errorPluginId.value = candidate?.plugin_id
  } finally {
    body.value?.scrollTo(0, 0)
    busy.value = null
  }
}

async function chooseCandidate(candidate: ScrapeCandidate) {
  if (mode.value !== 'replace_all') {
    await apply(candidate)
    return
  }
  selected.value = candidate
  await nextTick()
  applyButton.value?.focus()
}
</script>

<template>
  <BaseModal class="scrape-modal" aria-label="在线刮削" @close="close">
    <header class="dialog-heading">
      <div>
        <h2>在线刮削</h2>
        <p class="muted small">{{ game.title }}</p>
      </div>
      <button class="icon-button" type="button" aria-label="关闭" :disabled="busy === 'apply' || busy === 'auto'" @click="close">
        <FluentIcon name="close" />
      </button>
    </header>

    <div v-if="busy === 'load' || plugins.length" class="scrape-controls">
      <form class="scrape-form" role="search" @submit.prevent="search()">
        <input v-model="query" type="search" aria-label="搜索词" autofocus :readonly="!!busy" placeholder="游戏名或插件支持的外部 ID">
        <button type="submit" :disabled="!!busy">
          <FluentIcon name="search" /> {{ busy === 'search' ? '正在搜索…' : '搜索' }}
        </button>
      </form>
      <div v-if="searchResult?.candidates.length" class="scrape-sources" role="group" aria-label="筛选来源">
        <button type="button" class="chip" :class="{ active: !sourceFilter }" :aria-pressed="!sourceFilter" @click="filterBy('')">
          全部 ({{ searchResult.candidates.length }})
        </button>
        <button v-for="[id, source] in sources" :key="id" type="button" class="chip"
          :class="{ active: sourceFilter === id }" :aria-pressed="sourceFilter === id" @click="filterBy(id)">
          {{ source.name }} ({{ source.count }})
        </button>
      </div>
    </div>

    <div ref="body" class="scrape-body">
      <p v-if="busy === 'load'" role="status" class="muted">正在加载刮削配置…</p>
      <p v-else-if="busy === 'search'" role="status" class="muted">正在搜索刮削来源…</p>
      <p v-else-if="!plugins.length && !error" class="notice">
        请先启用可用插件。
        <RouterLink :to="pluginConfigPath()">前往插件配置 →</RouterLink>
      </p>
      <p v-if="error" class="error small" role="alert">
        {{ error }}
        <RouterLink :to="pluginConfigPath(errorPluginId)">前往插件配置 →</RouterLink>
      </p>
      <div v-if="result" class="notice scrape-result" role="status">
        <template v-if="'status' in result">
          <strong>{{ autoLabels[result.status] }}</strong>
          <div v-if="result.plugin_id">
            插件 {{ pluginName(result.plugin_id) }}
            <span v-if="pluginName(result.plugin_id) !== result.plugin_id" class="muted small">（{{ result.plugin_id }}）</span>
          </div>
          <div v-if="result.matched_id">匹配 ID {{ result.matched_id }}</div>
          <RouterLink v-if="result.status === 'failed'" :to="pluginConfigPath(result.plugin_id)">前往插件配置 →</RouterLink>
        </template>
        <template v-else>
          <strong>已更新 {{ result.updated_fields.length }} 个字段和 {{ result.updated_assets.length }} 张艺术图</strong>
          <div v-if="result.updated_screenshots">已更新 {{ result.updated_screenshots }} 张预览图</div>
          <div v-if="result.updated_fields.length">字段 {{ result.updated_fields.map(resultLabel).join('、') }}</div>
          <div v-if="result.updated_assets.length">艺术图 {{ result.updated_assets.map(resultLabel).join('、') }}</div>
        </template>
        <ul v-if="result.warnings.length">
          <li v-for="(warning, index) in result.warnings" :key="index">{{ resultLabel(warning) }}</li>
        </ul>
      </div>
      <template v-if="searchResult">
        <p class="muted small">检索词：{{ searchResult.query }}</p>
        <p v-for="source in searchResult.errors" :key="source.plugin_id" class="notice scrape-source-notice small" role="status">
          {{ source.plugin_name }} 暂不可用。
          <RouterLink :to="pluginConfigPath(source.plugin_id)">前往插件配置 →</RouterLink>
        </p>
        <p v-if="!searchResult.candidates.length && plugins.length" class="muted" role="status">
          「{{ searchResult.query }}」未找到候选。
        </p>
        <ul v-if="visibleCandidates.length" class="scrape-candidates" aria-label="搜索候选">
          <li v-for="candidate in visibleCandidates" :key="candidateKey(candidate)">
            <button type="button" class="scrape-candidate" :disabled="!!busy"
              :aria-pressed="selected === candidate" @click="selected = candidate" @dblclick="chooseCandidate(candidate)">
              <span class="scrape-poster">
                <img v-if="candidate.thumb_url && !failedPosters.has(candidateKey(candidate))"
                  :src="candidate.thumb_url" alt="" loading="lazy" referrerpolicy="no-referrer"
                  @error="failedPosters.add(candidateKey(candidate))">
                <span v-else class="scrape-poster-placeholder" aria-hidden="true">{{ [...candidate.title][0] }}</span>
                <span class="scrape-source-badge">{{ candidate.plugin_name }}</span>
              </span>
              <span class="scrape-card-details">
                <span v-if="candidate.is_current" class="scrape-current-badge">当前绑定</span>
                <strong class="scrape-card-title">{{ candidate.title }}</strong>
                <span v-if="candidate.year || candidate.subtitle" class="scrape-card-meta muted small">
                  {{ [candidate.year, candidate.subtitle].filter(Boolean).join(' · ') }}
                </span>
                <span class="scrape-card-meta muted small">外部 ID {{ candidate.id }}</span>
              </span>
            </button>
          </li>
        </ul>
      </template>
    </div>

    <footer v-if="plugins.length" class="scrape-footer">
      <div class="scrape-footer-row">
        <label>
          落盘策略
          <select v-model="mode" :disabled="!!busy">
            <option v-for="(label, value) in scrapeModeLabels" :key="value" :value="value">{{ label }}</option>
          </select>
        </label>
        <div class="scrape-actions">
          <button type="button" :disabled="!!busy" @click="apply()">
            <FluentIcon name="wand" /> {{ busy === 'auto' ? '正在匹配…' : '一键自动匹配' }}
          </button>
          <button ref="applyButton" type="button" class="primary" :disabled="!!busy || !selected" @click="selected && apply(selected)">
            {{ busy === 'apply' ? '正在应用…' : '应用所选' }}
          </button>
        </div>
      </div>
      <p v-if="mode === 'replace_all'" class="small warning">插件返回的内容可能覆盖已有元数据与艺术图。</p>
    </footer>
  </BaseModal>
</template>

<style scoped>
.scrape-modal {
  position: fixed;
  width: min(920px, calc(100vw - 40px));
  max-height: calc(100dvh - 40px);
  margin: auto;
  color: var(--text-primary);
  overflow: hidden;
}
.scrape-modal[open] {
  display: flex;
  flex-direction: column;
  gap: 16px;
}
.dialog-heading h2, .dialog-heading p { margin: 0; }
.dialog-heading p { margin-top: 4px; overflow-wrap: anywhere; }
.scrape-controls, .scrape-footer, .dialog-heading { flex: none; }
.scrape-form { display: grid; grid-template-columns: minmax(0, 1fr) auto; gap: 8px; }
.scrape-sources { display: flex; flex-wrap: wrap; gap: 8px; margin-top: 12px; }
.scrape-body {
  min-height: 0;
  overflow: auto;
  overscroll-behavior: contain;
  padding: 5px;
  margin: -5px;
}
.scrape-body > p { margin: 0 0 12px; }
.scrape-source-notice { padding: 8px 12px; }
.scrape-candidates {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(156px, 1fr));
  gap: 12px;
  list-style: none;
  padding: 0;
  margin: 0;
}
.scrape-candidates li { min-width: 0; }
.scrape-candidate {
  display: flex;
  flex-direction: column;
  align-items: stretch;
  justify-content: flex-start;
  gap: 0;
  width: 100%;
  height: 100%;
  padding: 0;
  border: 1px solid var(--stroke-subtle);
  border-radius: var(--radius-card);
  background: var(--card-fill);
  overflow: hidden;
  text-align: left;
}
.scrape-candidate[aria-pressed="true"] {
  background: var(--accent-subtle);
  border-color: var(--accent);
  outline: 1px solid var(--accent);
}
.scrape-candidate[aria-pressed="true"]:focus-visible { outline-width: 2px; }
.scrape-poster {
  position: relative;
  display: grid;
  aspect-ratio: 2 / 3;
  background: var(--surface2);
}
.scrape-poster img {
  position: absolute;
  inset: 0;
  width: 100%;
  aspect-ratio: 2 / 3;
  object-fit: cover;
}
.scrape-poster-placeholder {
  display: grid;
  place-items: center;
  color: var(--text-secondary);
  font-size: 2.5rem;
  font-weight: 600;
}
.scrape-source-badge {
  position: absolute;
  top: 8px;
  left: 8px;
  right: 8px;
  width: fit-content;
  max-width: calc(100% - 16px);
  padding: 3px 8px;
  border-radius: 6px;
  background: var(--layer-elevated);
  color: var(--text-primary);
  font-size: 12px;
}
.scrape-card-details { display: grid; gap: 4px; padding: 8px 10px 10px; }
.scrape-current-badge {
  justify-self: start;
  padding: 2px 6px;
  border-radius: 4px;
  background: var(--accent-subtle);
  color: var(--text-primary);
  font-size: 12px;
}
.scrape-card-title {
  display: -webkit-box;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
  overflow: hidden;
  overflow-wrap: anywhere;
}
.scrape-source-badge, .scrape-card-meta {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.scrape-footer { padding-top: 12px; border-top: 1px solid var(--stroke-subtle); }
.scrape-footer-row, .scrape-actions, .scrape-footer label {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.scrape-footer-row { justify-content: space-between; }
.scrape-footer label { margin: 0; }
.scrape-footer select { width: auto; margin: 0; }
.scrape-footer p { margin: 8px 0 0; }
.scrape-result { margin-bottom: 12px; overflow-wrap: anywhere; }
@media (max-width: 580px) {
  .scrape-modal { padding: 16px; }
}
@media (max-height: 540px) {
  .scrape-modal[open] { overflow: auto; }
  .scrape-body { min-height: min(180px, 35dvh); }
}
</style>
