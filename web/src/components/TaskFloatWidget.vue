<script setup lang="ts">
import { computed, onUnmounted, ref, watch } from 'vue'
import type { Library } from '../api'
import { isAdmin } from '../state/auth'
import { activeScrapeJobs, activeTaskCount, cancelLibraryScan, cancelScrapeJob, isScanCancelling, jobPercent, scanPercent, scanStatusText, tasks } from '../state/tasks'
import { catalog } from '../state/catalog'
import { libraryPath } from '../utils/slug'
import FluentIcon from './FluentIcon.vue'
import LibraryJobDialog from './LibraryJobDialog.vue'
import ProgressRing from './ProgressRing.vue'
import TaskProgressBar from './TaskProgressBar.vue'

const open = ref(false)
const completed = ref(false)
const showCompleted = computed(() => completed.value && !tasks.taskError)
const selectedLibrary = ref<Library | null>(null)
let completionTimer: number | undefined

const rows = computed(() => catalog.libraries.flatMap(library => {
  const job = activeScrapeJobs.value.find(job => job.library_id === library.id)
  return library.scanning || job ? [{ library, job }] : []
}))

const percent = computed(() => {
  if (completed.value) return 100
  const scanningRows = rows.value.filter(row => row.library.scanning)
  if (scanningRows.length) {
    if (scanningRows.some(row => scanPercent(row.library) === undefined)) return undefined
    const total = scanningRows.reduce((sum, row) => sum + (row.library.scan_progress?.total ?? 0), 0)
    const processed = scanningRows.reduce((sum, row) => sum + (row.library.scan_progress?.processed ?? 0), 0)
    return total ? Math.min(100, Math.round(processed / total * 100)) : undefined
  }
  const total = activeScrapeJobs.value.reduce((sum, job) => sum + job.total, 0)
  const processed = activeScrapeJobs.value.reduce((sum, job) => sum + job.processed, 0)
  return total ? Math.min(100, Math.round(processed / total * 100)) : 0
})

function dismissCompleted() {
  window.clearTimeout(completionTimer)
  completed.value = false
}

watch(activeTaskCount, (count, previous) => {
  dismissCompleted()
  if (count === 0 && previous > 0) {
    open.value = false
    completed.value = true
    completionTimer = window.setTimeout(dismissCompleted, 5000)
  }
})

onUnmounted(dismissCompleted)

function toggle() {
  if (showCompleted.value) dismissCompleted()
  else open.value = !open.value
}
</script>

<template>
  <Teleport to="body">
    <div v-if="activeTaskCount || completed || tasks.taskError" class="task-float" @keydown.esc.stop="open = false">
      <section v-if="open" id="active-task-panel" class="modal-surface task-float-panel" aria-label="后台任务">
        <header class="task-progress-row">
          <strong>后台任务</strong>
          <button type="button" class="icon-button" aria-label="收起后台任务" @click="open = false">
            <FluentIcon name="close" />
          </button>
        </header>
        <p v-if="tasks.taskError" class="error small" role="alert">{{ tasks.taskError }}</p>
        <div v-for="{ library, job } in rows" :key="library.id" class="task-float-row">
          <div class="task-progress-row">
            <RouterLink :to="libraryPath(library)" @click="open = false">{{ library.name }}</RouterLink>
            <button v-if="isAdmin" type="button" class="text-button" @click="selectedLibrary = library">明细</button>
          </div>
          <template v-if="library.scanning">
            <div class="task-progress-row small">
              <span class="muted">{{ scanStatusText(library) }}</span>
              <button v-if="isAdmin" type="button" class="text-button" :disabled="isScanCancelling(library)" @click="cancelLibraryScan(library)">
                {{ isScanCancelling(library) ? '取消中…' : '取消' }}
              </button>
            </div>
            <TaskProgressBar
              :value="scanPercent(library) !== undefined ? library.scan_progress?.processed : undefined"
              :max="scanPercent(library) !== undefined ? library.scan_progress?.total : undefined"
              label="目录扫描进度"
            />
          </template>
          <template v-if="job">
            <TaskProgressBar :value="job.processed" :max="job.total || 1" label="刮削进度" />
            <div class="task-progress-row small">
              <span class="muted">
                {{ job.status === 'queued' ? '等待刮削' : '正在刮削元数据' }} · {{ job.processed }} / {{ job.total }} ({{ jobPercent(job) }}%)
              </span>
              <button
                type="button"
                class="text-button"
                :disabled="tasks.cancellingJobs.includes(job.id)"
                @click="cancelScrapeJob(job)"
              >{{ tasks.cancellingJobs.includes(job.id) ? '取消中…' : '取消' }}</button>
            </div>
          </template>
        </div>
      </section>
      <button
        type="button"
        class="modal-surface task-float-trigger"
        :aria-expanded="showCompleted ? undefined : open"
        :aria-controls="open ? 'active-task-panel' : undefined"
        :aria-label="showCompleted ? '后台任务已结束，点击收起' : undefined"
        @click="toggle"
      >
        <ProgressRing :percent="percent" />
        <span v-if="tasks.taskError" class="warning" aria-live="polite">任务状态异常</span>
        <span v-else aria-live="polite">{{ showCompleted ? '已完成' : `${activeTaskCount} 项后台任务` }}</span>
      </button>
    </div>
    <LibraryJobDialog v-if="selectedLibrary" :library="selectedLibrary" @close="selectedLibrary = null" />
  </Teleport>
</template>

<style scoped>
.task-float {
  position: fixed;
  right: 24px;
  bottom: 24px;
  z-index: 21;
  display: grid;
  justify-items: end;
  gap: 10px;
}

.task-float > .task-float-trigger {
  display: flex;
  align-items: center;
  gap: 8px;
  width: auto;
  padding: 5px 14px 5px 6px;
  border-radius: 999px;
  font-size: 13px;
}

.task-float-trigger .task-ring {
  width: 36px;
  height: 36px;
}

.task-float > .task-float-panel {
  width: min(360px, calc(100vw - 48px));
  max-height: calc(100dvh - 110px);
  padding: 14px 16px;
  overflow-wrap: anywhere;
}

.task-float-row {
  display: grid;
  gap: 6px;
  border-top: 1px solid var(--stroke-subtle);
  padding-top: 8px;
  margin-top: 8px;
}
</style>
