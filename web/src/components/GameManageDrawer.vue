<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { platforms } from '../state/meta'
import { groupPlatforms, platformName } from '../utils/platform'
import { isAdmin } from '../state/auth'
import GameScrapeDialog from './GameScrapeDialog.vue'
import FluentIcon from './FluentIcon.vue'
import { api, type Detail, type Executable, type Meta, type Slot } from '../api'
import { catalog, refreshCatalog } from '../state/catalog'
import { errorMessage } from '../utils/validation'
import { toast } from '../state/toast'
import { copyText } from '../utils/format'
import { buildLaunchOptions } from '../utils/steam'

const props = defineProps<{ game: Detail; stamp: number }>()
const emit = defineEmits<{ close: []; updated: [game: Detail] }>()

const slots: { key: Slot; size: string }[] = [
  { key: 'cover_p', size: '600 × 900' },
  { key: 'cover_wide', size: '920 × 430' },
  { key: 'hero', size: '1920 × 620' },
  { key: 'logo', size: '透明图' },
  { key: 'icon', size: '图标' },
]

function initial(g = props.game): Meta {
  return {
    platform: g.platform_override ?? null,
    title: g.has_metadata ? g.title : '',
    sort_title: g.sort_title,
    version: g.version || '',
    summary: g.summary || '',
    launch: { ...g.launch },
    steam: {
      tags: [...g.steam.tags],
      proton: { ...g.steam.proton, env: { ...g.steam.proton.env } },
    },
    external_ids: { ...g.external_ids },
  }
}

const form = ref<Meta>(initial())
const platformGroups = computed(() => groupPlatforms(platforms.value))
const automaticPlatform = computed(() => !props.game.platform_override && props.game.platform
  ? `自动识别（当前：${platformName(platforms.value, props.game.platform)}）`
  : '自动识别')
const showLaunch = computed(() => {
  const platform = form.value.platform ?? props.game.platform
  return props.game.source_kind !== 'rom' && (!platform || platform === 'pc')
})
const tags = ref(props.game.steam.tags.join(', '))
const env = ref(Object.entries(props.game.steam.proton.env).map(([key, value]) => ({ key, value })))
const candidates = ref<Executable[]>([])
const selected = ref('')
const busy = ref(false)
const candidateError = ref('')
const deleteSlot = ref<Slot | null>(null)
const deleteScreenshotId = ref<string | null>(null)
const visible = ref(true)
const scraping = ref(false)
const savedForm = computed(() => JSON.stringify(initial()))
const isDirty = computed(() => JSON.stringify(form.value) !== savedForm.value
  || tags.value !== props.game.steam.tags.join(', ')
  || JSON.stringify(env.value.map(({ key, value }) => [key, value])) !== JSON.stringify(Object.entries(props.game.steam.proton.env)))

const proton = computed(() => ({
  ...form.value.steam.proton,
  env: Object.fromEntries(env.value.filter(entry => entry.key).map(entry => [entry.key, entry.value])),
}))

const preview = computed(() => buildLaunchOptions(form.value.launch, proton.value))

const metaPath = computed(() =>
  catalog.overview?.data_dir
    ? `${catalog.overview.data_dir.replace(/[\\/]+$/, '')}/meta/${props.game.id}/`
    : `<data_dir>/meta/${props.game.id}/`
)

function reset(game = props.game) {
  form.value = initial(game)
  tags.value = game.steam.tags.join(', ')
  env.value = Object.entries(game.steam.proton.env).map(([key, value]) => ({ key, value }))
  selected.value = ''
}

async function loadCandidates() {
  try {
    candidates.value = (await api.executables(props.game.id)).executables
    candidateError.value = ''
  } catch (e) {
    candidates.value = []
    candidateError.value = errorMessage(e)
  }
}

watch(savedForm, () => reset())

function choose() {
  const choice = candidates.value.find(c => c.path === selected.value)
  if (choice) {
    form.value.launch.exe = choice.path
    form.value.launch.working_dir = choice.working_dir
  }
}

async function copy(text: string) {
  try {
    await copyText(text)
    toast('已复制')
  } catch (e) {
    toast(errorMessage(e))
  }
}

async function save() {
  if (busy.value) return
  busy.value = true
  try {
    const meta: Meta = {
      ...form.value,
      steam: {
        ...form.value.steam,
        tags: tags.value
          .split(/[,，]/)
          .map(t => t.trim())
          .filter(Boolean),
        proton: proton.value,
      },
    }
    const updatedGame = await api.saveMeta(props.game.id, meta)
    reset(updatedGame)
    emit('updated', updatedGame)
    await refreshCatalog()
    toast('配置已保存')
  } catch (e) {
    toast(`保存失败：${errorMessage(e)}`)
  } finally {
    busy.value = false
  }
}

async function asset(slot: Slot, file?: File) {
  if (busy.value) return
  busy.value = true
  try {
    const result = file
      ? await api.uploadAsset(props.game.id, slot, file)
      : await api.deleteAsset(props.game.id, slot)
    emit('updated', { ...props.game, assets: result.assets })
    await refreshCatalog()
    toast(file ? '素材已更新' : '素材已删除')
  } catch (e) {
    toast(`操作失败：${errorMessage(e)}`)
  } finally {
    busy.value = false
  }
}

function upload(slot: Slot, event: Event) {
  const input = event.target as HTMLInputElement
  if (input.files?.[0]) asset(slot, input.files[0])
  input.value = ''
}

async function screenshot(file?: File, screenshotId?: string) {
  if (busy.value) return
  busy.value = true
  try {
    const result = file
      ? await api.uploadScreenshot(props.game.id, file)
      : await api.deleteScreenshot(props.game.id, screenshotId!)
    emit('updated', { ...props.game, screenshots: result.screenshots })
    await refreshCatalog()
    toast(file ? '预览图已上传' : '预览图已删除')
  } catch (e) {
    toast(`操作失败：${errorMessage(e)}`)
  } finally {
    busy.value = false
  }
}

function uploadScreenshot(event: Event) {
  const input = event.target as HTMLInputElement
  if (input.files?.[0]) screenshot(input.files[0])
  input.value = ''
}

function close() {
  visible.value = false
}

function dismiss() {
  if (visible.value && (!isDirty.value || window.confirm('放弃未保存的修改？'))) close()
}

function onKey(event: KeyboardEvent) {
  if (event.key === 'Escape' && !event.repeat && !scraping.value) dismiss()
}

onMounted(() => {
  document.addEventListener('keydown', onKey)
  document.body.classList.add('drawer-open')
  if (showLaunch.value && props.game.source_kind !== 'archive') loadCandidates()
})

onUnmounted(() => {
  document.removeEventListener('keydown', onKey)
  document.body.classList.remove('drawer-open')
})
</script>

<template>
  <Transition name="drawer" :duration="{ enter: 320, leave: 240 }" appear @after-leave="emit('close')">
    <div v-if="visible" class="drawer-overlay" @click.self="dismiss">
      <aside class="drawer" role="dialog" aria-modal="true" aria-label="预配置与素材管理">
        <header class="drawer-header">
          <div>
            <h2>预配置与素材管理</h2>
            <span class="muted">{{ game.title }}</span>
          </div>
          <button class="icon-button close" aria-label="关闭" @click="close">
            <FluentIcon name="close" />
          </button>
        </header>

        <div class="drawer-body">
          <div v-if="isAdmin" class="actions">
            <button type="button" :disabled="busy" @click="scraping = true">
              <FluentIcon name="wand" /> 在线刮削
            </button>
          </div>
          <p class="muted">{{ [...game.category_path, game.folder_name].join(' / ') }}</p>

          <section class="drawer-section">
            <h3>基础信息</h3>
            <label>
              所属平台
              <select v-model="form.platform">
                <option :value="null">{{ automaticPlatform }}</option>
                <optgroup v-for="group in platformGroups" :key="group.id" :label="group.label">
                  <option v-for="item in group.platforms" :key="item.id" :value="item.id">{{ item.name }}</option>
                </optgroup>
              </select>
            </label>
            <label>
              标题
              <input v-model="form.title" placeholder="留空时使用文件夹名">
            </label>
            <label>
              排序标题
              <input v-model="form.sort_title">
            </label>
            <label>
              版本
              <input v-model="form.version">
            </label>
            <label>
              标签 <span class="muted">（逗号分隔）</span>
              <input v-model="tags">
            </label>
            <label>
              简介
              <textarea v-model="form.summary" rows="4" />
            </label>
          </section>

          <section v-if="showLaunch" class="drawer-section">
            <h3>启动项与 Steam 预配置</h3>
            <p v-if="game.source_kind === 'archive'" class="muted small">
              归档源不支持自动扫描压缩包内文件，可手动填写解压后的启动程序相对路径。
            </p>
            <template v-else>
              <label>
                自动发现可执行文件
                <select v-model="selected" @change="choose">
                  <option value="">选择候选文件</option>
                  <option v-for="c in candidates" :key="c.path" :value="c.path">
                    {{ c.path }}
                  </option>
                </select>
              </label>
              <p v-if="candidateError" class="error small">
                候选文件加载失败：{{ candidateError }}
                <button class="text-button" @click="loadCandidates">重试</button>
              </p>
              <button @click="loadCandidates">刷新候选</button>
            </template>

            <label>
              launch.exe
              <input v-model="form.launch.exe">
            </label>

            <label>
              working_dir
              <input v-model="form.launch.working_dir">
            </label>

            <label>
              launch.args
              <input v-model="form.launch.args">
            </label>

            <label>
              Proton 工具
              <input v-model="form.steam.proton.tool">
            </label>

            <div class="field-label">Proton 环境变量</div>
            <div v-for="(entry, i) in env" :key="i" class="env-row">
              <input v-model="entry.key" aria-label="环境变量名称" placeholder="名称">
              <input v-model="entry.value" aria-label="环境变量值" placeholder="值">
              <button aria-label="删除环境变量" @click="env.splice(i, 1)">
                <FluentIcon name="close" />
              </button>
            </div>
            <button @click="env.push({ key: '', value: '' })">
              <FluentIcon name="plus" /> 添加环境变量
            </button>

            <label>
              自定义 LaunchOptions
              <input v-model="form.steam.proton.launch_options" placeholder="留空则自动拼装">
            </label>

            <div class="copy-row">
              <span>LaunchOptions 实时预览</span>
              <button @click="copy(preview)">
                <FluentIcon name="copy" /> 复制
              </button>
            </div>
            <pre>{{ preview || '暂无启动参数' }}</pre>
          </section>

          <section class="drawer-section">
            <h3>艺术图槽位</h3>
            <div v-for="slot in slots" :key="slot.key" class="asset-row">
              <div class="asset-preview">
                <img
                  v-if="game.assets[slot.key]"
                  :src="`${game.assets[slot.key]}?v=${stamp}`"
                  :alt="slot.key"
                >
                <span v-else>未提供</span>
              </div>
              <div class="asset-content">
                <strong>{{ slot.key }}</strong>
                <small class="muted">{{ slot.size }}</small>
                <div class="asset-actions">
                  <label :class="['upload', 'button', { disabled: busy }]">
                    {{ game.assets[slot.key] ? '替换' : '上传' }}
                    <input
                      type="file"
                      :disabled="busy"
                      accept="image/png,image/jpeg,image/webp"
                      @change="upload(slot.key, $event)"
                    >
                  </label>
                  <a
                    v-if="game.assets[slot.key]"
                    :href="`${game.assets[slot.key]}?v=${stamp}`"
                    download
                    class="button"
                  >
                    下载
                  </a>
                  <template v-if="game.assets[slot.key]">
                    <button
                      v-if="deleteSlot !== slot.key"
                      :disabled="busy"
                      @click="deleteSlot = slot.key"
                    >
                      删除
                    </button>
                    <template v-else>
                      <button :disabled="busy" @click="asset(slot.key); deleteSlot = null">
                        确认删除
                      </button>
                      <button @click="deleteSlot = null">取消</button>
                    </template>
                  </template>
                </div>
              </div>
            </div>
          </section>
          <section class="drawer-section">
            <h3>预览图集 <span class="muted">{{ game.screenshots.length }} / 16</span></h3>
            <div class="screenshot-list">
              <div v-for="(item, index) in game.screenshots" :key="item.id" class="screenshot-item">
                <img :src="`${item.url}?v=${stamp}`" :alt="`预览图 ${index + 1}`">
                <button
                  v-if="deleteScreenshotId !== item.id"
                  :disabled="busy"
                  :aria-label="`删除预览图 ${index + 1}`"
                  @click="deleteScreenshotId = item.id"
                >删除</button>
                <template v-else>
                  <button :disabled="busy" @click="screenshot(undefined, item.id); deleteScreenshotId = null">
                    确认删除
                  </button>
                  <button @click="deleteScreenshotId = null">取消</button>
                </template>
              </div>
            </div>
            <label :class="['upload', 'button', { disabled: busy || game.screenshots.length >= 16 }]">
              上传预览图
              <input type="file" accept="image/png,image/jpeg,image/webp" :disabled="busy || game.screenshots.length >= 16" @change="uploadScreenshot">
            </label>
          </section>
          <details v-if="isAdmin" class="drawer-section">
            <summary>高级 / 存储路径</summary>
            <div class="copy-row">
              <span>item_id：{{ game.id }}</span>
              <button @click="copy(game.id)">
                <FluentIcon name="copy" /> 复制
              </button>
            </div>
            <div class="copy-row">
              <span>{{ metaPath }}</span>
              <button @click="copy(metaPath)">
                <FluentIcon name="copy" /> 复制
              </button>
            </div>
          </details>
        </div>
        <footer class="drawer-footer actions end">
          <button type="button" @click="close">取消</button>
          <button type="button" @click="reset()">重置修改</button>
          <button type="button" class="primary" :disabled="busy" @click="save">保存配置</button>
        </footer>
      </aside>
    </div>
  </Transition>
  <GameScrapeDialog
    v-if="isAdmin && scraping && visible"
    :key="game.id"
    :game="game"
    @close="scraping = false"
    @applied="emit('updated', $event)"
  />
</template>

<style scoped>
:global(body.drawer-open) {
  overflow: hidden;
}
.drawer-overlay {
  background: var(--overlay-bg);
  position: fixed;
  inset: 0;
  z-index: 20;
  display: flex;
  justify-content: end;
}
.drawer {
  width: min(580px,100%);
  height: 100%;
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
.drawer-header {
  flex: none;
  display: flex;
  justify-content: space-between;
  align-items: start;
  padding: 24px;
  border-bottom: 1px solid var(--line); background: var(--acrylic-fallback);
}
.drawer-header h2 {
  margin: 0 0 5px;
}
.drawer-header > div {
  min-width: 0;
  overflow-wrap: anywhere;
}
.drawer-header .muted {
  display: -webkit-box;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
  overflow: hidden;
}
.drawer-body {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  overscroll-behavior: contain;
  padding: 24px;
}
.drawer-footer {
  flex: none;
  padding: 16px 24px;
  border-top: 1px solid var(--line);
  background: var(--acrylic-fallback);
}
.drawer-body>label, .drawer-section>label {
  margin-bottom: 15px;
}
.copy-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  font-size: 12px;
  margin: 12px 0;
  overflow-wrap: anywhere;
}
.copy-row button, .asset-actions .button, .asset-actions button {
  padding: 6px 9px;
  font-size: 12px;
}
.drawer-section {
  border-top: 1px solid var(--line);
  margin-top: 24px;
  padding-top: 24px;
}
.drawer-section h3 { color: var(--text); letter-spacing: 0;
}
.drawer-section h3 span {
  color: var(--text);
  letter-spacing: 0;
  margin-left: 8px;
}
.env-row {
  display: flex;
  gap: 8px;
  margin-bottom: 8px;
}
.env-row input {
  flex: 1;
}
.drawer pre {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  background: var(--bg);
  padding: 14px;
  border-radius: 8px;
  font-size: 12px;
  min-height: 50px;
}
.asset-row {
  display: flex;
  gap: 15px;
  padding: 14px 0;
  border-bottom: 1px solid var(--line);
}
.asset-preview {
  width: 84px;
  height: 66px;
  flex: none;
  display: grid;
  place-items: center;
  border-radius: 8px;
  background: var(--bg);
  overflow: hidden;
  font-size: 11px;
  color: var(--muted);
}
.asset-preview img {
  width: 100%;
  height: 100%;
  object-fit: contain;
}
.asset-content {
  display: grid;
  gap: 5px;
}
.asset-actions {
  display: flex;
  gap: 6px;
  flex-wrap: wrap;
}
.upload {
  cursor: pointer;
}
.upload input {
  display: none;
}
@media(max-width:560px) {
  .drawer-body {
    padding: 18px;
  }
}
.drawer { background: var(--acrylic-bg); }
@media (prefers-reduced-transparency: reduce) { .drawer { background: var(--acrylic-fallback); } }
@supports not (backdrop-filter: blur(1px)) { .drawer { background: var(--acrylic-fallback); } }
.upload.disabled { opacity: .5; cursor: not-allowed; }
.screenshot-list { display: grid; grid-template-columns: repeat(auto-fill, minmax(120px, 1fr)); gap: 12px; margin-bottom: 12px; }
.screenshot-item { min-width: 0; display: grid; gap: 6px; }
.screenshot-item img { width: 100%; aspect-ratio: 16 / 9; object-fit: cover; border-radius: 8px; background: var(--bg); }
</style>
