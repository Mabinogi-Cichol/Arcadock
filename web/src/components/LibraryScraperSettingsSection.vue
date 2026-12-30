<script setup lang="ts">
import { scrapeModeLabels, type ScraperConfig, type SystemSettings } from '../api'
import { metadataLanguages, metadataLanguageName } from '../utils/language'
import FluentIcon from './FluentIcon.vue'
const scraper = defineModel<ScraperConfig>('scraper', { required: true })
defineProps<{
  busy: boolean; showScraper: boolean; loadingPlugins: boolean; pluginLoadFailed: boolean
  pluginOptions: { id: string; compatible: boolean; plugin?: { name: string; enabled: boolean } }[]
  systemSettings: SystemSettings | null; systemSettingsError: string
}>()
const emit = defineEmits<{ toggle: []; provider: [id: string]; move: [index: number, target: number] }>()
function toggleScraper() { emit('toggle') }
function toggleProvider(id: string) { emit('provider', id) }
function moveProvider(index: number, target: number) { emit('move', index, target) }
</script>

<template>
      <section class="editor-section">
        <div class="scan-rule-row">
          <h3 class="editor-section-title">
            元数据刮削 <span class="muted small">· {{ scraper.enabled ? '已启用' : '已停用' }}</span>
          </h3>
          <button type="button" class="text-button" :aria-expanded="showScraper" @click="toggleScraper">
            {{ showScraper ? '收起' : '自定义' }}
          </button>
        </div>
        <template v-if="showScraper">
          <label class="scraper-check">
            <input v-model="scraper.enabled" type="checkbox" role="switch" :disabled="busy"> 启用整库刮削
          </label>
          <p v-if="loadingPlugins" class="muted small" role="status">正在加载插件…</p>
          <p v-if="pluginLoadFailed" class="notice small" role="status">插件列表暂不可用，当前显示已选插件。</p>
          <h4>插件优先级</h4>
          <ol class="scraper-providers">
            <li v-for="(id, index) in scraper.providers" :key="id">
              <label class="scraper-check">
                <input type="checkbox" checked :disabled="busy || scraper.providers.length === 1" @change="toggleProvider(id)">
                <span>
                  {{ pluginOptions.find(option => option.id === id)?.plugin?.name ?? id }}
                  <span v-if="pluginOptions.find(option => option.id === id)?.compatible === false"
                    class="platform-warning small">不支持当前平台，刮削时将自动跳过</span>
                </span>
              </label>
              <div class="actions">
                <button type="button" class="icon-button" :aria-label="`上移 ${id}`" :disabled="busy || index === 0" @click="moveProvider(index, index - 1)">
                  <FluentIcon name="chevron-up" />
                </button>
                <button type="button" class="icon-button" :aria-label="`下移 ${id}`" :disabled="busy || index === scraper.providers.length - 1" @click="moveProvider(index, index + 1)">
                  <FluentIcon name="chevron-down" />
                </button>
              </div>
            </li>
          </ol>
          <template v-for="{ id, plugin, compatible } in pluginOptions" :key="id">
            <label v-if="compatible && !scraper.providers.includes(id)" class="scraper-check">
              <input type="checkbox" :disabled="busy" @change="toggleProvider(id)">
              {{ plugin?.name ?? id }}
              <span v-if="plugin && !plugin.enabled" class="muted small">（全局已停用）</span>
            </label>
          </template>
          <label>
            默认策略
            <select v-model="scraper.default_mode" :disabled="busy">
              <option v-for="(label, value) in scrapeModeLabels" :key="value" :value="value">{{ label }}</option>
            </select>
          </label>
          <p v-if="systemSettingsError" class="error small" role="alert">无法读取系统设置：{{ systemSettingsError }}</p>
          <label>
            首选元数据语言
            <select v-model="scraper.language" :disabled="busy">
              <option :value="null">默认（跟随系统设置{{ systemSettings ? `：${metadataLanguageName(systemSettings.metadata_language)}` : '' }}）</option>
              <option v-if="scraper.language && !Object.hasOwn(metadataLanguages, scraper.language)" :value="scraper.language">{{ scraper.language }}</option>
              <option v-for="(label, code) in metadataLanguages" :key="code" :value="code">{{ label }}</option>
            </select>
          </label>
          <label>
            第二语言（回退）
            <select v-model="scraper.fallback_language" :disabled="busy">
              <option :value="null">默认（跟随系统设置{{ systemSettings ? `：${metadataLanguageName(systemSettings.metadata_fallback_language)}` : '' }}）</option>
              <option value="">不回退（仅使用首选语言）</option>
            <option v-if="scraper.fallback_language && !Object.hasOwn(metadataLanguages, scraper.fallback_language)" :value="scraper.fallback_language">{{ scraper.fallback_language }}</option>
              <option v-for="(label, code) in metadataLanguages" :key="code" :value="code">{{ label }}</option>
            </select>
          </label>
        </template>
      </section>
</template>

<style scoped>
.editor-section {
  margin: 0;
  padding: 18px 20px 20px;
  border: 1px solid var(--stroke-subtle);
  border-radius: 12px;
  background: var(--layer-default);
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.editor-section-title {
  margin: 0;
  font-size: 13px;
  font-weight: 700;
  color: var(--text-primary);
  letter-spacing: 0.02em;
}

.editor-section label {
  margin: 0;
}

.section-hint {
  margin: -6px 0 2px;
}

.scraper-providers { padding: 0; margin: 0; list-style: none; }
.scraper-providers li { display: flex; justify-content: space-between; align-items: center; gap: 8px; }
.scraper-providers .actions { margin-top: 0; flex-wrap: nowrap; }
@media (any-pointer: coarse) {
  .scraper-providers .icon-button {
    width: 36px;
    height: 36px;
  }
}
.scraper-check { display: flex; align-items: center; gap: 8px; overflow-wrap: anywhere; }
.scraper-check input { width: auto; margin: 0; }
.platform-warning {
  display: inline-block;
  margin-left: 8px;
  padding: 1px 8px;
  border-radius: 999px;
  border: 1px solid var(--stroke-subtle);
  background: var(--control-fill-secondary, var(--layer-default));
  color: var(--text-secondary);
  vertical-align: middle;
}

.scan-rule-row { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; justify-content: space-between; }
</style>
