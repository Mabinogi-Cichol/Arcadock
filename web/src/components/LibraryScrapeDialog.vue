<script setup lang="ts">
import { onMounted, ref } from 'vue'
import {
  api,
  libraryScanModeLabels,
  type AdminLibrary,
  type LibraryScanMode,
} from '../api'
import { errorMessage, scanAccepted, toast } from '../state/catalog'
import FluentIcon from './FluentIcon.vue'

const props = defineProps<{
  library: AdminLibrary
}>()
const emit = defineEmits<{
  close: []
}>()

const dialog = ref<HTMLDialogElement>()
const mode = ref<LibraryScanMode>('incremental')
const busy = ref(false)
const error = ref('')

onMounted(() => dialog.value?.showModal())

function closeOnBackdrop(event: MouseEvent) {
  const rect = dialog.value!.getBoundingClientRect()
  if (event.clientX < rect.left || event.clientX > rect.right || event.clientY < rect.top || event.clientY > rect.bottom) close()
}

function close() {
  if (busy.value) return
  dialog.value?.close()
  emit('close')
}

async function start() {
  if (busy.value) return
  busy.value = true
  error.value = ''
  try {
    scanAccepted(await api.rescanLibrary(props.library.id, { mode: mode.value }))
  } catch (e) {
    error.value = `扫描失败：${errorMessage(e)}`
    return
  } finally {
    busy.value = false
  }
  close()
  toast(`已开始扫描「${props.library.name}」`)
}
</script>

<template>
  <dialog ref="dialog" class="modal-surface scrape-modal" aria-label="扫描游戏库" @cancel.prevent="close" @click.self="closeOnBackdrop">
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
      <p v-if="error" class="error small" role="alert">{{ error }}</p>
      <div class="actions end">
        <button type="button" :disabled="busy" @click="close">取消</button>
        <button type="submit" class="primary" :disabled="busy">
          {{ busy ? '正在提交…' : '开始扫描' }}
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
</style>
