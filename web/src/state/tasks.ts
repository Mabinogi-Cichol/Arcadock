import { computed, onMounted, onUnmounted, reactive, watch } from 'vue'
import { api, type Library, type LibraryRescanResponse, type ScrapeJob } from '../api'
import { errorMessage } from '../utils/validation'
import { isAdmin, isAuthenticated } from './auth'
import { catalog } from './catalog'
import { toast } from './toast'

export const tasks = reactive({
  scrapeJobs: [] as ScrapeJob[],
  cancellingJobs: [] as string[],
  cancellingScans: [] as string[],
  taskError: '',
})

let session = 0
let pendingTasks: Promise<boolean> | null = null
const scansAcceptedDuringRead = new Set<string>()

export function clearTasks() {
  session++
  pendingTasks = null
  scansAcceptedDuringRead.clear()
  tasks.scrapeJobs = []
  tasks.cancellingJobs = []
  tasks.cancellingScans = []
  tasks.taskError = ''
}

export function isActiveJob(job: ScrapeJob) {
  return job.status === 'queued' || job.status === 'running'
}

export const activeScrapeJobs = computed(() => tasks.scrapeJobs.filter(isActiveJob))
export const activeTaskCount = computed(() =>
  catalog.libraries.filter(library => library.scanning).length + activeScrapeJobs.value.length
)

export function latestLibraryJob(libraryId: string) {
  return activeScrapeJobs.value.find(job => job.library_id === libraryId)
    ?? tasks.scrapeJobs.find(job => job.library_id === libraryId)
}

export function jobPercent(job: ScrapeJob) {
  return job.total ? Math.min(100, Math.round(job.processed / job.total * 100)) : 0
}

export function isScanCancelling(library: Pick<Library, 'id' | 'scan_progress'>) {
  return tasks.cancellingScans.includes(library.id) || Boolean(library.scan_progress?.cancelling)
}

export function scanPercent(library: Pick<Library, 'id' | 'scanning' | 'scan_progress'>) {
  const progress = library.scan_progress
  if (!library.scanning || !progress || progress.phase === 'discovering' || isScanCancelling(library) || progress.total <= 0) return undefined
  return Math.min(100, Math.round(progress.processed / progress.total * 100))
}

export function scanStatusText(library: Pick<Library, 'id' | 'scanning' | 'scan_progress'>) {
  const progress = library.scan_progress
  if (isScanCancelling(library)) return '正在取消扫描…'
  if (progress?.phase === 'discovering') return `正在发现游戏目录 · 已扫描 ${progress.scanned_dirs ?? 0} 个目录，发现 ${progress.discovered_games ?? 0} 款游戏`
  const percent = scanPercent(library)
  if (progress && percent !== undefined) {
    return `正在扫描本地目录 · ${progress.processed} / ${progress.total} (${percent}%)`
  }
  return '正在发现游戏目录…'
}

export function scanAccepted(result: LibraryRescanResponse) {
  if (result.scanning) scansAcceptedDuringRead.add(result.library_id)
  const library = catalog.libraries.find(lib => lib.id === result.library_id)
  if (library) library.scanning = result.scanning
}

export function refreshTaskState(): Promise<boolean> {
  if (pendingTasks) return pendingTasks
  const currentSession = session
  scansAcceptedDuringRead.clear()
  pendingTasks = (async () => {
    // The backend enqueues scraping before clearing the scan flag.
    const { libraries } = await api.libraries()
    if (currentSession !== session) return false
    const jobs = isAdmin.value ? (await api.listScrapeJobs()).jobs : []
    if (currentSession !== session) return false
    const previousLibraries = new Map(catalog.libraries.map(library => [library.id, library]))
    const previousScans = catalog.libraries.filter(library => library.scanning)
    const activeJobIds = new Set(jobs.filter(isActiveJob).map(job => job.id))
    for (const library of libraries) {
      if (scansAcceptedDuringRead.has(library.id)) library.scanning = true
      const previousCovers = previousLibraries.get(library.id)?.preview_covers
      // Keep the collage's loaded images when a poll returns the same URLs.
      if (previousCovers?.length === library.preview_covers.length
        && previousCovers.every((url, index) => url === library.preview_covers[index])) {
        library.preview_covers = previousCovers
      }
    }
    const scanningIds = new Set(libraries.filter(library => library.scanning).map(library => library.id))
    const scanFinished = previousScans.some(library => !scanningIds.has(library.id))
    const jobFinished = activeScrapeJobs.value.some(job => !activeJobIds.has(job.id))
    catalog.libraries = libraries
    tasks.scrapeJobs = jobs
    tasks.cancellingJobs = tasks.cancellingJobs.filter(id => activeJobIds.has(id))
    tasks.cancellingScans = tasks.cancellingScans.filter(id => scanningIds.has(id))
    tasks.taskError = ''
    return scanFinished || jobFinished
  })().finally(() => {
    if (currentSession === session) pendingTasks = null
  })
  return pendingTasks
}

async function refreshAfterCancellation(currentSession: number) {
  if (pendingTasks) await pendingTasks.catch(() => false)
  if (currentSession === session) await refreshTaskState()
}

export async function cancelScrapeJob(job: ScrapeJob) {
  if (!isAdmin.value || !isActiveJob(job) || tasks.cancellingJobs.includes(job.id)) return
  const currentSession = session
  tasks.cancellingJobs.push(job.id)
  try {
    await api.cancelScrapeJob(job.id)
    if (currentSession === session) {
      toast('已请求取消刮削任务')
      void refreshAfterCancellation(currentSession).catch(error => { if (currentSession === session) tasks.taskError = `任务状态刷新失败：${errorMessage(error)}` })
    }
  } catch (error) {
    if (currentSession !== session) return
    tasks.cancellingJobs = tasks.cancellingJobs.filter(id => id !== job.id)
    toast(`取消刮削任务失败：${errorMessage(error)}`)
  }
}

export async function cancelLibraryScan(library: Library) {
  if (!isAdmin.value || !library.scanning || isScanCancelling(library)) return
  const currentSession = session
  tasks.cancellingScans.push(library.id)
  try {
    await api.cancelLibraryScan(library.id)
    if (currentSession === session) {
      toast('已请求取消扫描')
      void refreshAfterCancellation(currentSession).catch(error => { if (currentSession === session) tasks.taskError = `任务状态刷新失败：${errorMessage(error)}` })
    }
  } catch (error) {
    if (currentSession !== session) return
    tasks.cancellingScans = tasks.cancellingScans.filter(id => id !== library.id)
    toast(`取消扫描失败：${errorMessage(error)}`)
  }
}

const pollInterval = 1000
const maxPollInterval = 10000

export function useTaskPolling(refreshOverview: () => Promise<void>) {
  let timer: number | undefined
  let delay = pollInterval
  let polling = false
  let mounted = false
  let resumeImmediately = false
  let overviewPending = false

  function schedule(wait = delay) {
    if (!mounted || document.hidden || !isAuthenticated.value
        || (!activeTaskCount.value && !overviewPending) || polling || timer !== undefined) return
    timer = window.setTimeout(poll, wait)
  }

  function stopTimer() {
    window.clearTimeout(timer)
    timer = undefined
  }

  async function poll() {
    timer = undefined
    if (document.hidden || !isAuthenticated.value) return
    polling = true
    const currentSession = session
    try {
      const finished = activeTaskCount.value ? await refreshTaskState() : false
      if (session !== currentSession) return
      delay = pollInterval
      overviewPending ||= finished
      if (overviewPending && !document.hidden) {
        overviewPending = false
        await refreshOverview().catch(error => {
          if (session === currentSession) toast(`游戏库刷新失败：${errorMessage(error)}`)
        })
      }
    } catch (error) {
      if (session === currentSession) {
        tasks.taskError = `任务状态刷新失败：${errorMessage(error)}`
        delay = Math.min(delay * 2, maxPollInterval)
      }
    } finally {
      polling = false
      const wait = resumeImmediately ? 0 : delay
      resumeImmediately = false
      schedule(wait)
    }
  }

  function visibilityChanged() {
    stopTimer()
    resumeImmediately = !document.hidden && polling
    if (document.hidden) return
    delay = pollInterval
    schedule(0)
  }

  watch([isAuthenticated, activeTaskCount], ([authed, count]) => {
    if (!authed) overviewPending = false
    if (authed && (count || overviewPending)) schedule()
    else {
      stopTimer()
      delay = pollInterval
    }
  })

  onMounted(() => {
    mounted = true
    document.addEventListener('visibilitychange', visibilityChanged)
    schedule()
  })
  onUnmounted(() => {
    mounted = false
    document.removeEventListener('visibilitychange', visibilityChanged)
    stopTimer()
  })
}
