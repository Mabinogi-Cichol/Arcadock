<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { useRouter } from 'vue-router'
import { api, ApiError, scrapeModeLabels, type AdminLibrary, type ScrapeMode } from '../api'
import { toast } from '../state/catalog'
import FluentIcon from './FluentIcon.vue'

const props = defineProps<{ library: AdminLibrary }>()
const emit = defineEmits<{ close: []; started: [] }>()
const router = useRouter()
const dialog = ref<HTMLDialogElement>()
const mode = ref<ScrapeMode>(props.library.scraper.default_mode)
const showJobs = ref(false)
const busy = ref(false)
const error = ref('')
const conflict = ref(false)
const jobsRoute = { path: '/console', query: { tab: 'libraries' }, hash: '#scrape-jobs' }

onMounted(() => dialog.value?.showModal())

function close() {
  if (busy.value) return
  dialog.value?.close()
  emit('close')
}

async function start() {
  if (busy.value || !props.library.scraper.enabled) return
  busy.value = true
  error.value = ''
  conflict.value = false
  try {
    await api.startLibraryScrape(props.library.id, { mode: mode.value })
  } catch (e) {
    conflict.value = e instanceof ApiError && e.status === 409
    error.value = conflict.value
      ? '此游戏库已有活跃的刮削任务，可在游戏库管理页查看进度。'
      : '无法启动批量刮削，请检查插件和游戏库配置。'
    return
  } finally {
    busy.value = false
  }
  toast(`已启动「${props.library.name}」的刮削任务`)
  emit('started')
  close()
  if (showJobs.value) void router.push(jobsRoute)
}
</script>

<template>
  <dialog ref="dialog" class="modal-surface scrape-modal" aria-label="刮削游戏库元数据" @cancel.prevent="close">
    <header class="dialog-heading">
      <div>
        <h2>刮削元数据</h2>
        <p class="muted small">{{ library.name }}</p>
      </div>
      <button class="icon-button" type="button" aria-label="关闭" :disabled="busy" @click="close">
        <FluentIcon name="close" />
      </button>
    </header>
    <form class="dialog-form" @submit.prevent="start">
      <p v-if="!library.scraper.enabled" class="notice" role="status">请先在游戏库设置中启用元数据刮削。</p>
      <label>
        落盘策略
        <select v-model="mode" autofocus :disabled="busy || !library.scraper.enabled">
          <option v-for="(label, value) in scrapeModeLabels" :key="value" :value="value">{{ label }}</option>
        </select>
      </label>
      <p v-if="mode === 'replace_all'" class="notice small">插件返回的内容可能覆盖已有元数据与艺术图。</p>
      <label class="scrape-checkbox">
        <input v-model="showJobs" type="checkbox" :disabled="busy"> 启动后查看任务进度
      </label>
      <p v-if="error" class="error small" role="alert">{{ error }}</p>
      <div class="actions end">
        <RouterLink v-if="conflict" class="button" :to="jobsRoute" @click="close">查看任务进度</RouterLink>
        <button type="button" :disabled="busy" @click="close">取消</button>
        <button type="submit" class="primary" :disabled="busy || !library.scraper.enabled">
          {{ busy ? '正在启动…' : '启动刮削' }}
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
