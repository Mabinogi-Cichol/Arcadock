<script setup lang="ts">
import BaseModal from './BaseModal.vue'
import { ref } from 'vue'
import {
  libraryScanModeLabels,
  type AdminLibrary,
  type LibraryScanMode,
} from '../api'
import { errorMessage } from '../utils/validation'
import { useLibraryActions } from '../composables/useLibraryActions'
import { toast } from '../state/toast'
import FluentIcon from './FluentIcon.vue'

const { scanLibrary } = useLibraryActions()

const props = defineProps<{
  library: AdminLibrary
}>()
const emit = defineEmits<{
  close: []
}>()

const mode = ref<LibraryScanMode>('incremental')
const busy = ref(false)
const error = ref('')

function close() {
  if (busy.value) return
  emit('close')
}

async function start() {
  if (busy.value) return
  busy.value = true
  error.value = ''
  try {
    await scanLibrary(props.library.id, { mode: mode.value })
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
  <BaseModal class="scrape-modal" aria-label="扫描游戏库" @close="close">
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
  </BaseModal>
</template>

<style scoped>
.scrape-modal {
  position: fixed;
  margin: auto;
  max-width: calc(100vw - 40px);
  color: var(--text-primary);
  overscroll-behavior: contain;
}
</style>
