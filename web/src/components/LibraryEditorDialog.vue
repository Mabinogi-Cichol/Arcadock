<script setup lang="ts">
import BaseModal from './BaseModal.vue'
import { computed, nextTick, onMounted, ref, useId, watch } from 'vue'
import { api, scrapeModeLabels, type ScraperConfig, type LibraryMutationResponse, type AdminLibrary, type AdminLibraryPath, type ScanConfig, type ScanMode, type ScanPreviewResult, type SystemSettings } from '../api'
import { loadServiceMeta, platforms, serviceMeta } from '../state/meta'
import { useLibraryActions } from '../composables/useLibraryActions'
import { toast } from '../state/toast'
import { errorMessage } from '../utils/validation'
import { metadataLanguages, metadataLanguageName } from '../utils/language'
import { groupPlatforms, platformName } from '../utils/platform'
import DirPickerDialog from './DirPickerDialog.vue'
import FluentIcon from './FluentIcon.vue'

const props = defineProps<{ library: AdminLibrary | null }>()
const emit = defineEmits<{
  close: []
  saved: [result: LibraryMutationResponse]
  'edit-image': []
}>()

const formId = useId()
const { scanLibrary } = useLibraryActions()
const name = ref(props.library?.name || '')
const contentMode = ref(props.library?.content_type === 'rom'
  ? (props.library.platform ? 'single' : 'mixed')
  : 'pc')
const initialContentMode = contentMode.value
const lockedPlatform = ref(props.library?.platform ?? '')
const libraryContent = computed<{ content_type: 'pc' | 'rom'; platform: string | null }>(() => ({
  content_type: contentMode.value === 'pc' ? 'pc' : 'rom',
  platform: contentMode.value === 'single' ? lockedPlatform.value || null : null,
}))
const platformGroups = computed(() => groupPlatforms(platforms.value.filter(item => item.id !== 'pc')))
const namePlaceholder = computed(() => libraryContent.value.platform
  ? `例如：${platformName(platforms.value, libraryContent.value.platform)}`
  : contentMode.value === 'pc' ? '例如：独立游戏' : '例如：经典游戏 ROM')
const slug = ref(props.library?.slug ?? '')
const paths = ref(props.library?.paths.map(p => p.raw) || [''])
const picker = ref<number | null>(null)
const busy = ref(false)
const error = ref('')
const initialScan: ScanConfig = props.library?.scan ?? { mode: 'auto' }
const showScanRules = ref(false)
const scraper = ref<ScraperConfig>(props.library
  ? {
      ...props.library.scraper,
      providers: [...props.library.scraper.providers],
      language: props.library.scraper.language ?? null,
      fallback_language: props.library.scraper.fallback_language ?? null,
    }
  : {
      providers: [...(serviceMeta.value?.default_plugins ?? ['steam', 'vndb'])],
      enabled: true,
      default_mode: 'fill_missing',
      language: null,
      fallback_language: null,
    })
const initialScraper = ref({ ...scraper.value, providers: [...scraper.value.providers] })
const scraperChanged = computed(() => JSON.stringify(scraper.value) !== JSON.stringify(initialScraper.value))
let providersEdited = false
const defaults = props.library ? Promise.resolve(null) : loadServiceMeta().then(meta => {
  if (meta && !providersEdited) {
    initialScraper.value.providers = [...meta.default_plugins]
    syncProviders()
  }
  return meta
})
function syncProviders() {
  if (providersEdited) return
  const providers = initialScraper.value.providers.filter(id => {
    if (contentMode.value === 'pc') return true
    const supported = serviceMeta.value?.plugins.find(plugin => plugin.id === id)?.supported_platforms
    if (!supported?.length) return true
    const target = libraryContent.value.platform
    return target ? supported.includes(target) : supported.some(platform => platform !== 'pc')
  })
  scraper.value.providers = providers.length ? providers : ['steam']
}
watch([contentMode, lockedPlatform], syncProviders)
watch(serviceMeta, () => {
  if (!props.library || contentMode.value !== initialContentMode || lockedPlatform.value !== (props.library.platform ?? '')) {
    syncProviders()
  }
})
const systemSettings = ref<SystemSettings | null>(null)
const systemSettingsError = ref('')
const showScraper = ref(false)
const fallbackPlugins = ref<{ id: string; name: string; enabled: boolean }[] | null>(null)
const loadingPlugins = ref(false)
const pluginLoadFailed = ref(false)
const pluginOptions = computed(() => {
  const available = serviceMeta.value?.plugins ?? fallbackPlugins.value ?? []
  const ids = new Set([...scraper.value.providers, ...available.map(plugin => plugin.id)])
  return [...ids].map(id => ({ id, plugin: available.find(plugin => plugin.id === id) }))
})

async function toggleScraper() {
  showScraper.value = !showScraper.value
  if (!showScraper.value || loadingPlugins.value || serviceMeta.value || fallbackPlugins.value) return
  loadingPlugins.value = true
  pluginLoadFailed.value = false
  try {
    if (!await loadServiceMeta()) {
      const { plugins } = await api.getPlugins()
      fallbackPlugins.value = plugins.map(({ manifest, settings }) => ({
        id: manifest.id, name: manifest.name, enabled: settings.enabled,
      }))
    }
  } catch {
    pluginLoadFailed.value = true
  } finally {
    loadingPlugins.value = false
  }
}

function toggleProvider(id: string) {
  providersEdited = true
  const providers = scraper.value.providers
  const index = providers.indexOf(id)
  if (index < 0) providers.push(id)
  else if (providers.length > 1) providers.splice(index, 1)
}

function moveProvider(index: number, target: number) {
  providersEdited = true
  const providers = scraper.value.providers
  const [id] = providers.splice(index, 1)
  providers.splice(target, 0, id)
}
const mode = ref(initialScan.mode)
const depth = ref<number | string>(initialScan.depth ?? 1)
const maxDepth = ref<number | string>(initialScan.max_depth ?? 5)
const standardLayout = ref(initialScan.use_standard_package_layout ?? false)
const includeArchives = ref(initialScan.include_archives ?? true)
const scanListFields = [
  { key: 'exclude_patterns', label: '排除目录模式', placeholder: '_tools, cache*' },
  { key: 'component_subdirs', label: '自定义组件子目录', placeholder: '本体, 补丁, 原始资源, 附加内容' },
  { key: 'force_game_paths', label: '强制游戏路径', placeholder: '相对路径，例如 RPG/游戏名' },
  { key: 'force_category_paths', label: '强制分类路径', placeholder: '相对路径，例如 PC/RPG' },
] as const
const scanLists = ref(scanListFields.map(({ key }) => initialScan[key]?.join('\n') ?? ''))
function editorSnapshot() {
  return JSON.stringify([
    name.value, slug.value, paths.value, mode.value, depth.value, maxDepth.value,
    standardLayout.value, includeArchives.value, scanLists.value, contentMode.value, libraryContent.value.platform,
  ])
}
const initialEditor = editorSnapshot()
const isDirty = computed(() => scraperChanged.value || editorSnapshot() !== initialEditor)
const modes: Record<ScanMode, string> = {
  auto: '自动识别（推荐）',
  fixed_depth: '固定层级',
  flat: '扁平直铺',
}
const matchedByLabels = new Map([
  ['rom_file', 'ROM 文件'],
  ['rom_disc_set', '多轨光盘'],
  ['rom_multidisc', '多碟 ROM'],
  ['wrapped_rom', '包裹 ROM'],
  ['wrapped_rom_multidisc', '包裹多碟'],
  ['rom_package_group', '多组件 ROM'],
  ['archive_file', '归档包'],
  ['archive_volume', '分卷归档'],
  ['wrapped_archive', '包裹归档'],
  ['wrapped_archive_volume', '包裹分卷'],
  ['archive_with_payload', '混合游戏目录'],
  ['wrapped_same_name', '同名套层目录'],
  ['flat', '平铺目录'],
  ['force_game_path', '指定游戏目录'],
  ['marker_file', '标记游戏目录'],
  ['leaf_dir', '游戏目录'],
  ['max_depth', '最深层目录'],
  ['fixed_depth:', '固定深度目录'],
  ['engine_dir:', '引擎游戏目录'],
  ['component_dir:', '组件包目录'],
  ['file_ext:', '可执行游戏目录'],
])
function matchedByLabel(value: string) {
  const separator = value.indexOf(':')
  const key = separator === -1 ? value : value.slice(0, separator + 1)
  return matchedByLabels.get(key) ?? value
}
const scanSummary = computed(() => {
  const suffix = includeArchives.value ? '' : ' · 不含压缩包'
  if (mode.value === 'fixed_depth') return `固定层级 · 深度 ${depth.value}${suffix}`
  if (mode.value === 'flat') return modes.flat + suffix
  const customized = maxDepth.value !== 5 || standardLayout.value || scanLists.value.some(value => value.trim())
  return (customized ? `自动识别 · 最大深度 ${maxDepth.value}` : '自动识别（默认）') + suffix
})
const scan = computed<ScanConfig | null>(() => {
  const activeDepth = mode.value === 'fixed_depth' ? depth.value : maxDepth.value
  if (mode.value !== 'flat' &&
      (typeof activeDepth !== 'number' || !Number.isInteger(activeDepth) || activeDepth < 1 || activeDepth > 10)) {
    return null
  }
  const changes: Partial<ScanConfig> = {}
  if (mode.value !== initialScan.mode) changes.mode = mode.value
  if (!includeArchives.value || initialScan.include_archives === false) {
    changes.include_archives = includeArchives.value
  }
  if (mode.value === 'fixed_depth' && depth.value !== initialScan.depth) {
    changes.depth = Number(depth.value)
  }
  if (mode.value === 'auto' && maxDepth.value !== (initialScan.max_depth ?? 5)) {
    changes.max_depth = Number(maxDepth.value)
  }
  if (standardLayout.value !== (initialScan.use_standard_package_layout ?? false)) {
    changes.use_standard_package_layout = standardLayout.value
  }
  scanListFields.forEach(({ key }, index) => {
    const value = scanLists.value[index]
    if (value !== (initialScan[key]?.join('\n') ?? '')) {
      changes[key] = value.split(/[\n,]/).map(item => item.trim()).filter(Boolean)
    }
  })
  return Object.keys(changes).length ? { ...initialScan, ...changes } : initialScan
})
const depthError = '请填写 1～10 之间的整数深度。'
const preview = ref<ScanPreviewResult | null>(null)
const previewBusy = ref(false)
const previewError = ref('')
const previewSummaryEl = ref<HTMLElement>()
let previewRevision = 0

watch([paths, scan, libraryContent], () => {
  previewRevision++
  preview.value = null
  previewError.value = ''
}, { deep: true, flush: 'sync' })

const missingPlatform = computed(() => contentMode.value === 'single' && !libraryContent.value.platform)

async function previewScan() {
  if (missingPlatform.value) {
    previewError.value = '请选择 ROM 平台。'
    return
  }
  const sourcePaths = paths.value.map(path => path.trim()).filter(Boolean)
  if (!sourcePaths.length) {
    previewError.value = '请先填写至少一条有效的目录路径。'
    return
  }
  if (!scan.value) {
    previewError.value = depthError
    return
  }
  const revision = previewRevision
  previewBusy.value = true
  previewError.value = ''
  preview.value = null
  try {
    const result = await api.scanPreview(sourcePaths, scan.value, libraryContent.value)
    if (revision === previewRevision) {
      preview.value = result
      await nextTick()
      previewSummaryEl.value?.scrollIntoView({ block: 'nearest' })
    }
  } catch (e) {
    if (revision === previewRevision) previewError.value = errorMessage(e)
  } finally {
    previewBusy.value = false
  }
}

function pathStatus(raw: string): AdminLibraryPath | null {
  if (!props.library) return null
  const trimmed = raw.trim()
  if (!trimmed) return null
  return props.library.paths.find(p => p.raw === trimmed) || null
}

function isPathOnline(info: AdminLibraryPath) {
  return info.exists && info.is_dir && info.readable
}

function beforeDismiss() {
  return !busy.value && picker.value === null
    && (!isDirty.value || window.confirm('放弃未保存的修改？'))
}
onMounted(async () => {
  try {
    systemSettings.value = await api.getSystemSettings()
  } catch (e) {
    systemSettingsError.value = errorMessage(e)
  }
})

async function save(event: SubmitEvent) {
  if (busy.value) return
  if (missingPlatform.value) {
    error.value = '请选择 ROM 平台。'
    return
  }
  const scanLibraryId = event.submitter?.getAttribute('value') === 'scan' ? props.library?.id : undefined
  if (
    !name.value.trim() ||
    !paths.value.length ||
    paths.value.some(p => !p.trim())
  ) {
    error.value = '请填写游戏库名称和至少一条有效目录路径。'
    return
  }
  if (!scan.value) {
    error.value = depthError
    showScanRules.value = true
    return
  }
  busy.value = true
  error.value = ''
  try {
    const meta = await defaults
    const current = scraper.value
    const useServerDefaults = !props.library && !meta && !providersEdited && contentMode.value === 'pc'
      && current.enabled && current.default_mode === 'fill_missing'
      && current.language === null && current.fallback_language === null
    if (!useServerDefaults && !current.providers.length) {
      error.value = '请至少选择一个插件。'
      showScraper.value = true
      return
    }
    const payload = {
      ...libraryContent.value,
      name: name.value.trim(),
      slug: slug.value.trim() || undefined,
      paths: paths.value.map(p => p.trim()),
      scan: props.library && scan.value === initialScan ? props.library.scan : scan.value,
      scraper: useServerDefaults ? undefined : current,
    }
    const result = props.library
      ? await api.updateLibrary(props.library.id, payload)
      : await api.createLibrary(payload)
    if (scanLibraryId) {
      try {
        await scanLibrary(scanLibraryId, { mode: 'fill_missing' })
      } catch (e) {
        toast(`游戏库已保存，扫描未启动：${errorMessage(e)}`)
      }
    }
    emit('saved', result)
  } catch (e) {
    error.value = errorMessage(e)
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <BaseModal class="library-editor-dialog" :aria-label="library ? '编辑游戏库' : '新建游戏库'"
    :before-dismiss="beforeDismiss" @close="emit('close')"
  >
    <div class="dialog-heading">
      <div>
        <h2>{{ library ? '管理设置与目录' : '新建游戏库' }}</h2>
        <p v-if="library" class="muted small">{{ library.name }}</p>
      </div>
      <button
        type="button"
        class="icon-button dialog-close-btn"
        aria-label="关闭弹窗"
        :disabled="busy"
        @click="emit('close')"
      >
        <FluentIcon name="close" />
      </button>
    </div>

    <form :id="formId" class="editor-form" @submit.prevent="save">
      <section class="editor-section">
        <h3 class="editor-section-title">基础信息</h3>
        <label>
          库内容与平台
          <select v-model="contentMode" :disabled="busy">
            <option value="pc">PC 免安装游戏</option>
            <option value="mixed">多平台游戏 ROM（自动识别）</option>
            <option value="single">单平台专属 ROM</option>
          </select>
        </label>
        <label v-if="contentMode === 'single'">
          ROM 平台
          <select v-model="lockedPlatform" :disabled="busy" required>
            <option value="" disabled>请选择平台</option>
            <optgroup v-for="group in platformGroups" :key="group.id" :label="group.label">
              <option v-for="item in group.platforms" :key="item.id" :value="item.id">{{ item.name }}</option>
            </optgroup>
          </select>
        </label>
        <label>
          名称
          <input v-model="name" :disabled="busy" required :placeholder="namePlaceholder">
        </label>
        <label>
          库 URL 别名
          <input v-model="slug" :disabled="busy" placeholder="留空时根据名称自动生成">
        </label>
      </section>

      <section class="editor-section">
        <h3 class="editor-section-title">目录源</h3>
        <p class="muted small section-hint">
          游戏库源目录保持只读访问，服务端不会向源目录写入任何文件。
        </p>

        <div
          v-for="(value, index) in paths"
          :key="index"
          class="editor-path-item"
        >
          <div class="path-row">
            <input v-model="paths[index]" :disabled="busy" aria-label="目录路径" required placeholder="/games/indie">
            <button
              type="button"
              class="path-browse-btn"
              :disabled="busy"
              @click="picker = index"
            >
              <FluentIcon name="folder" />
              <span>浏览目录</span>
            </button>
            <button
              type="button"
              class="icon-button path-remove-btn"
              :disabled="busy || paths.length === 1"
              aria-label="移除该目录"
              title="移除该目录"
              @click="paths.splice(index, 1)"
            >
              <FluentIcon name="trash" />
            </button>
          </div>
          <div v-if="pathStatus(value)" class="editor-path-status">
            <span
              class="status-dot"
              :class="isPathOnline(pathStatus(value)!) ? 'is-online' : 'is-offline'"
            ></span>
            <span
              class="small"
              :class="isPathOnline(pathStatus(value)!) ? 'success' : 'error'"
            >
              {{ isPathOnline(pathStatus(value)!) ? '在线' : '离线' }}
            </span>
            <span class="muted small editor-path-resolved">{{ pathStatus(value)!.resolved }}</span>
          </div>
        </div>

        <button type="button" class="add-path-btn" :disabled="busy" @click="paths.push('')">
          <FluentIcon name="plus" /> 添加目录
        </button>
      </section>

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
          <p ref="previewSummaryEl" class="muted small" role="status">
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
                {{ pluginOptions.find(option => option.id === id)?.plugin?.name ?? id }}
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
          <template v-for="{ id, plugin } in pluginOptions" :key="id">
            <label v-if="!scraper.providers.includes(id)" class="scraper-check">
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
    </form>

    <footer class="editor-footer">
      <p v-if="busy" class="notice editor-busy-notice" role="status">
        <FluentIcon name="refresh" class="spinning" />
        <span>正在保存配置…</span>
      </p>

      <p v-if="error" class="error" role="alert">{{ error }}</p>

      <div class="actions editor-actions">
        <button
          v-if="library"
          type="button"
          class="editor-image-btn"
          :disabled="busy"
          @click="emit('edit-image')"
        >
          <FluentIcon name="image" /> 修改封面图
        </button>
        <div class="actions end close-push">
          <button type="button" :disabled="busy" @click="emit('close')">取消</button>
          <button type="submit" :form="formId" class="primary" :disabled="busy">
            <FluentIcon v-if="busy" name="refresh" class="spinning" />
            <span>{{ busy ? '正在保存…' : '保存' }}</span>
          </button>
          <button v-if="library && scraperChanged" type="submit" :form="formId" value="scan" :disabled="busy">
            保存并立即扫描补全
          </button>
        </div>
      </div>
    </footer>
  </BaseModal>

    <DirPickerDialog
      v-if="picker !== null"
      :initial-path="paths[picker]"
      @close="picker = null"
      @select="path => { if (picker !== null) paths[picker] = path; picker = null }"
    />
</template>

<style scoped>
.path-row { display: flex; align-items: center; gap: 8px; margin-bottom: 8px; }
@media (max-width:1023px) { .path-row { flex-wrap: wrap; } .path-row input { flex-basis: 100%; } }
.library-editor-dialog {
  width: min(760px, 92vw);
  max-height: min(90dvh, calc(100dvh - 24px));
  padding: 0;
  overflow: hidden;
}
.library-editor-dialog[open] {
  display: flex;
  flex-direction: column;
}
.library-editor-dialog .dialog-heading, .editor-footer {
  flex: none;
  padding: 16px 32px;
}
.library-editor-dialog .dialog-heading > div { min-width: 0; }
.library-editor-dialog .dialog-heading p {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.editor-footer {
  border-top: 1px solid var(--stroke-subtle);
}

.editor-form {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  overscroll-behavior: contain;
  padding: 4px 32px 16px;
  display: flex;
  flex-direction: column;
  gap: 18px;
}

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

.editor-path-item {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.editor-path-item .path-row {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 0;
  flex-wrap: nowrap;
}

.editor-path-item .path-row input {
  flex: 1 1 auto;
  width: auto;
  min-width: 0;
  height: 40px;
  padding: 0 12px;
}

.editor-path-item .path-row button {
  flex: 0 0 auto;
  white-space: nowrap;
  height: 40px;
}

.path-browse-btn {
  padding: 0 14px;
  gap: 6px;
}

.path-remove-btn {
  width: 40px;
  height: 40px;
  padding: 0;
  flex: 0 0 40px;
  border: 1px solid var(--line);
  background: var(--surface2);
  color: var(--text-secondary);
}

.path-remove-btn:hover:not(:disabled) {
  color: var(--danger);
  border-color: color-mix(in srgb, var(--danger) 40%, transparent);
  background: color-mix(in srgb, var(--danger) 10%, transparent);
}

.editor-path-status {
  display: flex;
  align-items: center;
  gap: 6px;
  padding-left: 2px;
}

.editor-path-resolved {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.add-path-btn {
  align-self: flex-start;
  height: 36px;
  padding: 0 14px;
  gap: 6px;
  white-space: nowrap;
}

.editor-busy-notice {
  display: flex;
  align-items: center;
  gap: 8px;
  margin: 0;
}

.editor-footer .editor-actions {
  margin-top: 4px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  flex-wrap: wrap;
}

.editor-actions .actions {
  margin-top: 0;
}

.editor-actions button {
  white-space: nowrap;
  min-width: 84px;
}

.close-push {
  margin-left: auto;
}

@media (max-width: 560px) {
  .library-editor-dialog .dialog-heading, .editor-form, .editor-footer {
    padding-inline: 18px;
  }
  .editor-path-item .path-row {
    flex-wrap: wrap;
  }
  .editor-path-item .path-row input {
    flex-basis: 100%;
  }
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
