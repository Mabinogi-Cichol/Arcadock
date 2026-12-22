<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { api, type ScrapeItemStatus, type ScrapeJob, type ScrapeJobDetail } from '../api'
import { cancelScrapeJob, catalog, errorMessage, isActiveJob, latestLibraryJob, scanPercent, scanStatusText } from '../state/catalog'
import { formatTime } from '../utils/format'
import { gamePath } from '../utils/slug'
import FluentIcon from './FluentIcon.vue'
import TaskProgressBar from './TaskProgressBar.vue'

const props = defineProps<{ library: { id: string; name: string } }>()
const emit = defineEmits<{ close: [] }>()
const dialog = ref<HTMLDialogElement>()
const detail = ref<ScrapeJobDetail | null>(null)
const error = ref('')
const scanningLibrary = computed(() => catalog.libraries.find(lib => lib.id === props.library.id && lib.scanning) ?? null)
const job = computed(() => latestLibraryJob(props.library.id))
const itemLabels: Record<ScrapeItemStatus, string> = {
  succeeded: '成功', skipped: '跳过', unmatched: '未匹配', failed: '失败',
}
const jobLabels: Record<ScrapeJob['status'], string> = {
  queued: '排队中', running: '刮削中', completed: '已完成', cancelled: '已取消', failed: '失败',
}
const counts = computed(() => {
  const result = { succeeded: 0, skipped: 0, unmatched: 0, failed: 0 }
  for (const item of detail.value?.items ?? []) result[item.status]++
  return result
})

watch(
  [() => job.value?.id, () => job.value?.status, () => job.value?.processed],
  async ([id], _, onCleanup) => {
    error.value = ''
    if (detail.value?.id !== id) detail.value = null
    if (!id) return
    let current = true
    onCleanup(() => { current = false })
    try {
      const data = await api.getScrapeJob(id)
      if (current) detail.value = data.job
    } catch (e) {
      if (current) error.value = `读取任务明细失败：${errorMessage(e)}`
    }
  },
  { immediate: true }
)

onMounted(() => dialog.value?.showModal())

function closeOnBackdrop(event: MouseEvent) {
  const rect = dialog.value!.getBoundingClientRect()
  if (event.clientX < rect.left || event.clientX > rect.right || event.clientY < rect.top || event.clientY > rect.bottom) close()
}

function close() {
  if (job.value && catalog.cancellingJobs.includes(job.value.id)) return
  dialog.value?.close()
  emit('close')
}
</script>

<template>
  <dialog ref="dialog" class="modal-surface library-job-dialog" aria-label="最近刮削记录" @cancel.prevent="close" @click.self="closeOnBackdrop">
    <header class="dialog-heading">
      <div>
        <h2>最近刮削记录</h2>
        <p class="muted small">{{ library.name }}</p>
      </div>
      <button class="icon-button" type="button" aria-label="关闭" @click="close">
        <FluentIcon name="close" />
      </button>
    </header>

    <template v-if="scanningLibrary">
      <p role="status">{{ scanStatusText(scanningLibrary) }}</p>
      <TaskProgressBar
        :value="scanPercent(scanningLibrary) !== undefined ? scanningLibrary.scan_progress?.processed : undefined"
        :max="scanPercent(scanningLibrary) !== undefined ? scanningLibrary.scan_progress?.total : undefined"
        label="目录扫描进度"
      />
    </template>
    <template v-if="job">
      <div class="task-progress-row">
        <div>
          <strong>{{ jobLabels[job.status] }} · {{ job.processed }} / {{ job.total }}</strong>
          <div class="muted small">{{ formatTime(job.created_at) }}</div>
        </div>
        <button
          v-if="isActiveJob(job)"
          type="button"
          :disabled="catalog.cancellingJobs.includes(job.id)"
          @click="cancelScrapeJob(job)"
        >
          {{ catalog.cancellingJobs.includes(job.id) ? '取消中…' : '取消任务' }}
        </button>
      </div>
      <TaskProgressBar :value="job.processed" :max="job.total || 1" label="刮削进度" />
      <p v-if="error" class="error small" role="alert">{{ error }}</p>
      <template v-if="detail">
        <div class="library-job-counts muted small">
          <span v-for="(label, status) in itemLabels" :key="status">{{ label }} {{ counts[status] }}</span>
        </div>
        <ul v-if="detail.items.length" class="library-job-items">
          <li v-for="item in detail.items" :key="item.item_id">
            <RouterLink :to="gamePath({ id: item.item_id, title: item.item_title })" @click="close">
              {{ item.item_title || '已移除的游戏' }}
            </RouterLink>
            · {{ itemLabels[item.status] }}
            <div v-for="(warning, index) in item.warnings" :key="index" class="muted small">{{ warning }}</div>
          </li>
        </ul>
        <p v-else class="muted small">暂无已处理的游戏。</p>
      </template>
      <p v-else-if="!error" class="muted small" role="status">正在读取任务明细…</p>
    </template>
    <p v-else class="muted small">暂无刮削记录。</p>
  </dialog>
</template>
