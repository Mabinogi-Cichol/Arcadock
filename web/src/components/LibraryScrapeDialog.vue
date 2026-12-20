<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { useRouter } from 'vue-router'
import {
  api,
  libraryScanModeLabels,
  type AdminLibrary,
  type LibraryRescanResponse,
  type LibraryScanMode,
} from '../api'
import { errorMessage, toast } from '../state/catalog'
import FluentIcon from './FluentIcon.vue'

const props = defineProps<{
  library: AdminLibrary
  showConsoleLink?: boolean
}>()
const emit = defineEmits<{
  close: []
  scanned: [result: LibraryRescanResponse]
}>()

const router = useRouter()
const dialog = ref<HTMLDialogElement>()
const mode = ref<LibraryScanMode>('incremental')
const showJobs = ref(false)
const busy = ref(false)
const error = ref('')
const jobsRoute = { path: '/console', query: { tab: 'libraries' } }

onMounted(() => dialog.value?.showModal())

function close() {
  if (busy.value) return
  dialog.value?.close()
  emit('close')
}

async function start() {
  if (busy.value) return
  busy.value = true
  error.value = ''
  let data: LibraryRescanResponse
  try {
    data = await api.rescanLibrary(props.library.id, { mode: mode.value })
  } catch (e) {
    error.value = `扫描失败：${errorMessage(e)}`
    return
  } finally {
    busy.value = false
  }
  if (data.scrape_job) {
    toast(
      `「${props.library.name}」扫描完成（${data.duration_ms} ms），已启动后台刮削（${data.scrape_job.total} 款）`
    )
  } else if (data.scrape_conflict) {
    toast(
      `「${props.library.name}」目录扫描完成（${data.duration_ms} ms），该库已有刮削任务正在运行`
    )
  } else {
    toast(
      `「${props.library.name}」扫描完成：耗时 ${data.duration_ms} ms · ${data.scan_errors.length} 条异常`
    )
  }
  emit('scanned', data)
  close()
  if (props.showConsoleLink && showJobs.value) void router.push(jobsRoute)
}
</script>

<template>
  <dialog ref="dialog" class="modal-surface scrape-modal" aria-label="扫描游戏库" @cancel.prevent="close">
    <header class="dialog-heading">
      <div>
        <h2>扫描游戏库</h2>
        <p class="muted small">{{ library.name }}</p>
      </div>
      <button class="icon-button" type="button" aria-label="关闭" :disabled="busy" @click="close">
        <FluentIcon name="close" />
      </button>
    </header>
    <form class="dialog-form" @submit.prevent="start">
      <label>
        扫描模式
        <select v-model="mode" autofocus :disabled="busy">
          <option v-for="(label, value) in libraryScanModeLabels" :key="value" :value="value">{{ label }}</option>
        </select>
      </label>
      <p v-if="!library.scraper.enabled" class="notice small" role="status">
        当前游戏库未启用在线元数据刮削，本次将仅扫描本地目录变更。
      </p>
      <p v-else-if="mode === 'replace_all'" class="notice small">
        全量刷新将覆盖已有元数据与艺术图（本地启动与 Proton 配置仍会保留）。
      </p>
      <label v-if="showConsoleLink" class="scrape-checkbox">
        <input v-model="showJobs" type="checkbox" :disabled="busy"> 启动后前往游戏库管理查看进度
      </label>
      <p v-if="error" class="error small" role="alert">{{ error }}</p>
      <div class="actions end">
        <button type="button" :disabled="busy" @click="close">取消</button>
        <button type="submit" class="primary" :disabled="busy">
          {{ busy ? '正在扫描…' : '开始扫描' }}
        </button>
      </div>
    </form>
  </dialog>
</template>

<style scoped>
.scrape-modal {
  position: fixed;
  margin: auto;
  max-width: calc(100vw - 40px);
  color: var(--text-primary);
  overscroll-behavior: contain;
}
.scrape-modal::backdrop { background: rgba(0, 0, 0, .38); }
.scrape-checkbox { display: flex; align-items: center; gap: 8px; }
.scrape-checkbox input { width: auto; margin: 0; }
</style>
