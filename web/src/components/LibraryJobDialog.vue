<script setup lang="ts">
import BaseModal from './BaseModal.vue'
import { computed, ref, watch } from 'vue'
import { api, type ScrapeJob, type ScrapeJobDetail } from '../api'
import { cancelLibraryScan, cancelScrapeJob, isActiveJob, isScanCancelling, latestLibraryJob, scanPercent, scanStatusText, tasks } from '../state/tasks'
import { catalog } from '../state/catalog'
import { errorMessage } from '../utils/validation'
import { formatTime } from '../utils/format'
import FluentIcon from './FluentIcon.vue'
import TaskProgressBar from './TaskProgressBar.vue'
import ScrapeJobResultPanel from './ScrapeJobResultPanel.vue'

const props = defineProps<{ library: { id: string; name: string } }>()
const emit = defineEmits<{ close: [] }>()
const detail = ref<ScrapeJobDetail | null>(null)
const error = ref('')
const scanningLibrary = computed(() => catalog.libraries.find(lib => lib.id === props.library.id && lib.scanning) ?? null)
const job = computed(() => latestLibraryJob(props.library.id))
const activeJob = computed(() => (job.value && isActiveJob(job.value) ? job.value : null))
const historyJob = computed(() => (job.value && !isActiveJob(job.value) ? job.value : null))
const historyExpanded = ref(!scanningLibrary.value)
const jobLabels: Record<ScrapeJob['status'], string> = {
  queued: '排队中', running: '刮削中', completed: '已完成', cancelled: '已取消', failed: '失败',
}

watch(
  () => historyJob.value?.id,
  () => {
    historyExpanded.value = !scanningLibrary.value
  }
)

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

function close() {
  emit('close')
}
</script>

<template>
  <BaseModal class="library-job-dialog" aria-label="任务进度与记录" @close="close">
    <header class="dialog-heading">
      <div>
        <h2>任务进度与记录</h2>
        <p class="muted small">{{ library.name }}</p>
      </div>
      <button class="icon-button" type="button" aria-label="关闭" @click="close">
        <FluentIcon name="close" />
      </button>
    </header>

    <section v-if="scanningLibrary || activeJob" class="library-job-section is-active" aria-label="当前进行中">
      <div class="library-job-section-head">
        <h3>当前进行中</h3>
        <span class="library-job-status-pill is-running">运行中</span>
      </div>

      <template v-if="scanningLibrary">
        <div class="task-progress-row">
          <p class="library-job-status-text" role="status">{{ scanStatusText(scanningLibrary) }}</p>
          <button type="button" :disabled="isScanCancelling(scanningLibrary)" @click="cancelLibraryScan(scanningLibrary)">
            {{ isScanCancelling(scanningLibrary) ? '取消中…' : '取消扫描' }}
          </button>
        </div>
        <TaskProgressBar
          :value="scanPercent(scanningLibrary) !== undefined ? scanningLibrary.scan_progress?.processed : undefined"
          :max="scanPercent(scanningLibrary) !== undefined ? scanningLibrary.scan_progress?.total : undefined"
          label="目录扫描进度"
        />
      </template>

      <template v-if="activeJob">
        <div class="task-progress-row">
          <div>
            <strong>{{ jobLabels[activeJob.status] }} · {{ activeJob.processed }} / {{ activeJob.total }}</strong>
            <div class="muted small">{{ formatTime(activeJob.created_at) }}</div>
          </div>
          <button
            type="button"
            :disabled="tasks.cancellingJobs.includes(activeJob.id)"
            @click="cancelScrapeJob(activeJob)"
          >
            {{ tasks.cancellingJobs.includes(activeJob.id) ? '取消中…' : '取消任务' }}
          </button>
        </div>
        <TaskProgressBar :value="activeJob.processed" :max="activeJob.total || 1" label="刮削进度" />
        <p v-if="error" class="error small" role="alert">{{ error }}</p>
        <p v-if="!detail && !error" class="muted small" role="status">正在读取任务明细…</p>
      </template>
    </section>

    <section v-if="historyJob" class="library-job-section is-history" aria-label="上次刮削记录">
      <div class="library-job-section-head">
        <div class="library-job-section-title">
          <h3>上次刮削记录</h3>
          <span class="library-job-status-pill" :class="`is-${historyJob.status}`">
            {{ jobLabels[historyJob.status] }} · {{ historyJob.processed }} / {{ historyJob.total }}
          </span>
        </div>
        <span class="muted small">{{ formatTime(historyJob.created_at) }}</span>
      </div>

      <p v-if="error" class="error small" role="alert">{{ error }}</p>
      <button
        v-if="detail && detail.items.length"
        type="button"
        class="library-job-history-toggle"
        :aria-expanded="historyExpanded"
        @click="historyExpanded = !historyExpanded"
      >
        <FluentIcon :name="historyExpanded ? 'chevron-down' : 'chevron-right'" />
        <span>{{ historyExpanded ? '收起明细' : `展开明细（共 ${detail.items.length} 项）` }}</span>
      </button>
      <p v-if="!detail && !error" class="muted small" role="status">正在读取任务明细…</p>
    </section>

    <ScrapeJobResultPanel
      v-if="detail"
      v-show="!!activeJob || historyExpanded || !detail.items.length"
      :job-id="detail.id"
      :items="detail.items"
      @navigate="close"
    />
    <p v-if="!scanningLibrary && !job" class="muted small">暂无扫描或刮削记录。</p>
  </BaseModal>
</template>

<style scoped>
.modal-surface.library-job-dialog {
  position: fixed;
  margin: auto;
  width: min(760px, calc(100vw - 40px));
  max-width: calc(100vw - 40px);
  display: flex;
  flex-direction: column;
  overflow: hidden;
  max-height: calc(100dvh - 40px);
  color: var(--text-primary);
  overflow-wrap: anywhere;
}
.dialog-heading { flex: none; }
.library-job-dialog .task-bar { margin-block: 10px 4px; }
.library-job-section {
  flex: none;
  min-width: 0;
  display: grid;
  gap: 10px;
  padding: 14px 16px;
  border-radius: 10px;
  border: 1px solid var(--stroke-elevation);
  background: var(--card-fill);
}
.library-job-section + .library-job-section { margin-top: 12px; }
.library-job-section.is-active {
  border-color: var(--accent);
}
.library-job-section.is-history {
  background: var(--layer-default);
  border-color: var(--stroke-subtle);
}
.library-job-section-head {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 6px 12px;
}
.library-job-section-title {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
}
.library-job-section-head h3 {
  margin: 0;
  font-size: 14px;
  font-weight: 600;
}
.library-job-status-text { margin: 0; }
.library-job-status-pill {
  display: inline-flex;
  align-items: center;
  padding: 2px 8px;
  border-radius: 999px;
  font-size: 12px;
  font-weight: 600;
  line-height: 1.5;
  color: var(--text-secondary);
  background: var(--control-rest);
  border: 1px solid var(--control-border);
}
.library-job-status-pill.is-running {
  color: var(--accent);
  background: var(--accent-subtle);
  border-color: transparent;
}
.library-job-status-pill.is-failed {
  color: var(--danger);
}
.library-job-history-toggle {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  justify-self: start;
  padding: 4px 10px;
  font-size: 12px;
  min-height: 28px;
}
</style>
