<script setup lang="ts">
import type { ScanMode, ScanPreviewResult } from '../api'
import { platforms } from '../state/meta'
import { platformName } from '../utils/platform'
const showScanRules = defineModel<boolean>('showScanRules', { required: true })
const mode = defineModel<ScanMode>('mode', { required: true })
const depth = defineModel<number | string>('depth', { required: true })
const maxDepth = defineModel<number | string>('maxDepth', { required: true })
const standardLayout = defineModel<boolean>('standardLayout', { required: true })
const includeArchives = defineModel<boolean>('includeArchives', { required: true })
const scanLists = defineModel<string[]>('scanLists', { required: true })
defineProps<{
  busy: boolean; previewBusy: boolean; previewError: string; preview: ScanPreviewResult | null
  scanSummary: string; modes: Record<ScanMode, string>
  scanListFields: readonly { key: string; label: string; placeholder: string }[]
  matchedByLabel: (value: string) => string
}>()
const emit = defineEmits<{ preview: []; 'preview-element': [el: HTMLElement | null] }>()
function previewScan() { emit('preview') }
</script>

<template>
      <section class="editor-section">
        <div class="scan-rule-row">
          <h3 class="editor-section-title">目录扫描规则 <span class="muted small">· {{ scanSummary }}</span></h3>
          <div class="actions">
            <button type="button" :disabled="busy || previewBusy" @click="previewScan">
              {{ previewBusy ? '正在预览…' : '预览扫描结果' }}
            </button>
            <button type="button" class="text-button" :aria-expanded="showScanRules" @click="showScanRules = !showScanRules">
              {{ showScanRules ? '收起' : '自定义' }}
            </button>
          </div>
        </div>

        <label v-if="showScanRules">
          扫描模式
          <select v-model="mode" :disabled="busy">
            <option v-for="(label, value) in modes" :key="value" :value="value">{{ label }}</option>
          </select>
        </label>
        <label class="scan-layout-toggle">
          <input v-model="includeArchives" type="checkbox" role="switch" :disabled="busy" aria-describedby="archive-scan-hint">
          扫描压缩包归档
        </label>
        <p id="archive-scan-hint" class="muted small section-hint">
          支持 .zip / .7z / .rar / .tar.* 及多卷归档，免解压直传下载。
        </p>

        <template v-if="showScanRules">
          <label v-if="mode === 'fixed_depth'">
            层级深度
            <input v-model.number="depth" type="number" min="1" max="10" required :disabled="busy">
          </label>
          <label v-if="mode === 'auto'">
            最大探测深度
            <input v-model.number="maxDepth" type="number" min="1" max="10" required :disabled="busy">
          </label>
          <label class="scan-layout-toggle">
            <input v-model="standardLayout" type="checkbox" role="switch" :disabled="busy" aria-describedby="standard-layout-hint">
            启用标准组件布局
          </label>
          <p id="standard-layout-hint" class="muted small section-hint">
            base / dlc / patch / update / translation / mod / archive / extras / manual / soundtrack
          </p>
          <label v-for="(field, index) in scanListFields" :key="field.key">
            {{ field.label }}
            <textarea v-model="scanLists[index]" rows="2" :placeholder="field.placeholder" :disabled="busy"></textarea>
          </label>
          <p class="muted small section-hint">列表可按行或用逗号分隔。强制路径相对于目录源。</p>
        </template>

        <p v-if="previewError" class="error" role="alert">{{ previewError }}</p>
        <template v-if="preview">
          <p :ref="el => emit('preview-element', el as HTMLElement | null)" class="muted small" role="status">
            识别 {{ preview.total_games }} 款游戏 · 跳过 {{ preview.ignored_count }} 个目录 ·
            耗时 {{ preview.duration_ms }} ms · {{ preview.truncated ? '样本已截断' : '样本未截断' }}
          </p>
          <ul v-if="preview.items.length" class="scan-preview-list" aria-label="扫描样本">
            <li v-for="(item, index) in preview.items" :key="index" class="scan-preview-item">
              <strong :title="item.relative_path">{{ item.folder_name }}</strong>
              <span v-if="item.category_path.length" class="chip">{{ item.category_path.join(' / ') }}</span>
              <span v-if="item.platform && item.platform !== 'pc'" class="chip">{{ platformName(platforms, item.platform, true) }}</span>
              <span class="status-badge badge-user" :title="item.matched_by">{{ matchedByLabel(item.matched_by) }}</span>
            </li>
          </ul>
          <ul v-if="preview.errors.length" class="scan-preview-list error" aria-label="扫描错误">
            <li v-for="(item, index) in preview.errors" :key="index">{{ item.path }} · {{ item.reason }}</li>
          </ul>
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

.scan-rule-row,
.scan-preview-item {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
}

.scan-rule-row {
  justify-content: space-between;
}

.editor-section .scan-layout-toggle {
  display: flex;
  align-items: center;
  gap: 8px;
}

.scan-layout-toggle input {
  margin: 0;
  accent-color: var(--accent);
}

.scan-preview-list {
  display: grid;
  gap: 6px;
  padding: 0;
  margin: 0;
  list-style: none;
  overflow-wrap: anywhere;
}
</style>
