<script setup lang="ts">
import { onMounted, ref } from 'vue'
import {
  api, scrapeModeLabels, type Detail, type PluginInfo, type ScrapeApplyResult,
  type ScrapeAutoResult, type ScrapeCandidate, type ScrapeMode,
} from '../api'
import { refreshCatalog, toast } from '../state/catalog'
import FluentIcon from './FluentIcon.vue'

const props = defineProps<{ game: Detail }>()
const emit = defineEmits<{ close: []; applied: [game: Detail] }>()

const dialog = ref<HTMLDialogElement>()
const plugins = ref<PluginInfo[]>([])
const pluginId = ref('')
const query = ref('')
const mode = ref<ScrapeMode>('fill_missing')
const searchResult = ref<Awaited<ReturnType<typeof api.scrapeSearch>> | null>(null)
const selected = ref<ScrapeCandidate | null>(null)
const result = ref<ScrapeApplyResult | ScrapeAutoResult | null>(null)
const busy = ref<'load' | 'search' | 'apply' | 'auto' | null>('load')
const error = ref('')
const autoLabels = { succeeded: '匹配成功', unmatched: '未匹配', failed: '刮削失败' }

function pluginName(id: string) {
  return plugins.value.find(plugin => plugin.manifest.id === id)?.manifest.name ?? id
}

onMounted(async () => {
  dialog.value?.showModal()
  try {
    const [report, libraries] = await Promise.all([api.getPlugins(), api.adminLibraries()])
    const config = libraries.libraries.find(library => library.id === props.game.library_id)?.scraper
    plugins.value = report.plugins.filter(plugin => plugin.settings.enabled)
    pluginId.value = config?.providers.find(id => plugins.value.some(plugin => plugin.manifest.id === id))
      ?? plugins.value[0]?.manifest.id ?? ''
    if (config) mode.value = config.default_mode
  } catch {
    error.value = '无法读取刮削配置，请关闭弹窗后重试。'
  } finally {
    busy.value = null
  }
})

function close() {
  if (busy.value === 'apply' || busy.value === 'auto') return
  dialog.value?.close()
  emit('close')
}

function resetSearch() {
  searchResult.value = null
  selected.value = null
  result.value = null
  error.value = ''
}

async function search() {
  if (!pluginId.value || busy.value) return
  resetSearch()
  busy.value = 'search'
  try {
    searchResult.value = await api.scrapeSearch(props.game.id, {
      plugin_id: pluginId.value, query: query.value.trim() || undefined,
    })
  } catch {
    error.value = '搜索失败，请检查插件配置与网络连接。'
  } finally {
    busy.value = null
  }
}

async function apply(candidate?: ScrapeCandidate) {
  if (!pluginId.value || busy.value) return
  busy.value = candidate ? 'apply' : 'auto'
  error.value = ''
  result.value = null
  try {
    const next = candidate
      ? await api.scrapeApply(props.game.id, { plugin_id: pluginId.value, external_id: candidate.id, mode: mode.value })
      : await api.scrapeAuto(props.game.id, { plugin_id: pluginId.value, mode: mode.value })
    result.value = next
    if (next.game) {
      emit('applied', next.game)
      void refreshCatalog().catch(() => toast('刮削结果已保存，游戏库摘要刷新失败。'))
    }
  } catch {
    error.value = '刮削失败，请检查插件配置与网络连接。'
  } finally {
    busy.value = null
  }
}
</script>

<template>
  <dialog ref="dialog" class="modal-surface scrape-modal" aria-label="在线刮削" @cancel.stop.prevent="close">
    <header class="dialog-heading">
      <div>
        <h2>在线刮削</h2>
        <p class="muted small">{{ game.title }}</p>
      </div>
      <button class="icon-button" type="button" aria-label="关闭" autofocus :disabled="busy === 'apply' || busy === 'auto'" @click="close">
        <FluentIcon name="close" />
      </button>
    </header>

    <p v-if="busy === 'load'" role="status" class="muted">正在加载插件…</p>
    <p v-else-if="!plugins.length && !error" class="notice">请先在控制台启用刮削插件。</p>
    <template v-if="plugins.length">
      <form class="scrape-form" @submit.prevent="search">
        <label>
          插件
          <select v-model="pluginId" :disabled="!!busy" @change="resetSearch">
            <option v-for="plugin in plugins" :key="plugin.manifest.id" :value="plugin.manifest.id">
              {{ plugin.manifest.name }}
            </option>
          </select>
        </label>
        <label>
          搜索词
          <input v-model="query" :disabled="!!busy" placeholder="留空时根据游戏目录名搜索">
        </label>
        <button type="submit" :disabled="!!busy">
          <FluentIcon name="search" /> {{ busy === 'search' ? '正在搜索…' : '搜索' }}
        </button>
      </form>

      <template v-if="searchResult">
        <p class="muted small">「{{ searchResult.query }}」找到 {{ searchResult.candidates.length }} 个候选</p>
        <ul v-if="searchResult.candidates.length" class="scrape-candidates" aria-label="搜索候选">
          <li v-for="candidate in searchResult.candidates" :key="candidate.id">
            <button type="button" class="scrape-candidate" :disabled="!!busy"
              :aria-pressed="selected === candidate" @click="selected = candidate">
              <img v-if="candidate.thumb_url" :src="candidate.thumb_url" alt="" loading="lazy" referrerpolicy="no-referrer">
              <span>
                <strong>{{ candidate.title }}</strong>
                <span v-if="candidate.year || candidate.subtitle" class="muted small">
                  {{ [candidate.year, candidate.subtitle].filter(Boolean).join(' · ') }}
                </span>
                <span class="muted small">外部 ID {{ candidate.id }}</span>
              </span>
            </button>
          </li>
        </ul>
      </template>

      <label>
        落盘策略
        <select v-model="mode" :disabled="!!busy">
          <option v-for="(label, value) in scrapeModeLabels" :key="value" :value="value">{{ label }}</option>
        </select>
      </label>
      <p v-if="mode === 'replace_all'" class="notice small">插件返回的内容可能覆盖已有元数据与艺术图。</p>
      <div class="actions end">
        <button type="button" :disabled="!!busy" @click="apply()">
          <FluentIcon name="wand" /> {{ busy === 'auto' ? '正在匹配…' : '一键自动匹配' }}
        </button>
        <button type="button" class="primary" :disabled="!!busy || !selected" @click="selected && apply(selected)">
          {{ busy === 'apply' ? '正在应用…' : '应用所选候选' }}
        </button>
      </div>
    </template>

    <p v-if="error" class="error small" role="alert">{{ error }}</p>
    <div v-if="result" class="notice scrape-result" role="status">
      <template v-if="'status' in result">
        <strong>{{ autoLabels[result.status] }}</strong>
        <div v-if="result.plugin_id">
          插件 {{ pluginName(result.plugin_id) }}
          <span v-if="pluginName(result.plugin_id) !== result.plugin_id" class="muted small">（{{ result.plugin_id }}）</span>
        </div>
        <div v-if="result.matched_id">匹配 ID {{ result.matched_id }}</div>
      </template>
      <template v-else>
        <strong>已更新 {{ result.updated_fields.length }} 个字段和 {{ result.updated_assets.length }} 张艺术图</strong>
        <div v-if="result.updated_fields.length">字段 {{ result.updated_fields.join('、') }}</div>
        <div v-if="result.updated_assets.length">艺术图 {{ result.updated_assets.join('、') }}</div>
      </template>
      <ul v-if="result.warnings.length">
        <li v-for="(warning, index) in result.warnings" :key="index">{{ warning }}</li>
      </ul>
    </div>
  </dialog>
</template>

<style scoped>
.scrape-modal {
  position: fixed;
  width: min(740px, calc(100vw - 40px));
  margin: auto;
  color: var(--text-primary);
  overscroll-behavior: contain;
}
.scrape-modal::backdrop { background: rgba(0, 0, 0, .38); }
.scrape-form { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 2fr) auto; align-items: end; gap: 12px; }
.scrape-form label { margin-bottom: 0; }
.scrape-candidates { display: grid; gap: 8px; list-style: none; padding: 0; max-height: 30vh; overflow: auto; }
.scrape-candidate { display: flex; width: 100%; justify-content: flex-start; gap: 12px; text-align: left; }
.scrape-candidate[aria-pressed="true"] { background: var(--accent-subtle); border-color: var(--accent); }
.scrape-candidate span { display: block; overflow-wrap: anywhere; }
.scrape-candidate img { width: 42px; height: 56px; object-fit: cover; border-radius: 4px; }
.scrape-result { margin-top: 16px; overflow-wrap: anywhere; }
@media (max-width: 580px) {
  .scrape-form { grid-template-columns: minmax(0, 1fr); }
}
</style>
