import { computed, reactive, watch } from 'vue'
import { api, type AdminOverview, type Library, type LibraryRescanResponse, type ScrapeJob } from '../api'
import { isAdmin, isAuthenticated } from './auth'

export interface ToastItem {
  id: number
  text: string
}

export const catalog = reactive<{
  bootError: string
  libraries: Library[]
  overview: AdminOverview | null
  scrapeJobs: ScrapeJob[]
  cancellingJobs: string[]
  taskError: string
  toasts: ToastItem[]
  revision: number
}>({
  bootError: '',
  libraries: [],
  overview: null,
  scrapeJobs: [],
  cancellingJobs: [],
  taskError: '',
  toasts: [],
  revision: 0,
})

export function isActiveJob(job: ScrapeJob) {
  return job.status === 'queued' || job.status === 'running'
}

export const activeScrapeJobs = computed(() => catalog.scrapeJobs.filter(isActiveJob))
export const activeTaskCount = computed(() =>
  catalog.libraries.filter(library => library.scanning).length + activeScrapeJobs.value.length
)

export function latestLibraryJob(libraryId: string) {
  return activeScrapeJobs.value.find(job => job.library_id === libraryId)
    ?? catalog.scrapeJobs.find(job => job.library_id === libraryId)
}

export function jobPercent(job: ScrapeJob) {
  return job.total ? Math.min(100, Math.round(job.processed / job.total * 100)) : 0
}

export function scanPercent(library: Pick<Library, 'scanning' | 'scan_progress'>) {
  const progress = library.scan_progress
  if (!library.scanning || !progress || progress.total <= 0) return undefined
  return Math.min(100, Math.round(progress.processed / progress.total * 100))
}

export function scanStatusText(library: Pick<Library, 'scanning' | 'scan_progress'>) {
  const progress = library.scan_progress
  const percent = scanPercent(library)
  if (progress && percent !== undefined) {
    return `正在扫描本地目录 · ${progress.processed} / ${progress.total} (${percent}%)`
  }
  return '正在发现游戏目录…'
}

export function scanAccepted(result: LibraryRescanResponse) {
  scansAcceptedDuringRead.add(result.library_id)
  const library = catalog.libraries.find(lib => lib.id === result.library_id)
  if (library) library.scanning = result.scanning
}

export function clearCatalog() {
  session++
  window.clearTimeout(taskPollTimer)
  taskPollTimer = undefined
  pendingTasks = null
  pendingRefresh = null
  scansAcceptedDuringRead.clear()
  catalog.libraries = []
  catalog.overview = null
  catalog.scrapeJobs = []
  catalog.cancellingJobs = []
  catalog.taskError = ''
  catalog.bootError = ''
  catalog.revision++
}

let session = 0
let taskPollTimer: number | undefined
let pendingTasks: Promise<boolean> | null = null
let pendingRefresh: Promise<void> | null = null
const scansAcceptedDuringRead = new Set<string>()

function refreshTaskState(): Promise<boolean> {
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
    catalog.scrapeJobs = jobs
    catalog.cancellingJobs = catalog.cancellingJobs.filter(id => activeJobIds.has(id))
    catalog.taskError = ''
    return scanFinished || jobFinished
  })().finally(() => {
    if (currentSession === session) pendingTasks = null
  })
  return pendingTasks
}

function scheduleTaskPoll() {
  if (!isAuthenticated.value || !activeTaskCount.value || taskPollTimer !== undefined) return
  const currentSession = session
  taskPollTimer = window.setTimeout(async () => {
    try {
      if (!isAuthenticated.value || !activeTaskCount.value) return
      if (await refreshTaskState() && currentSession === session) {
        await refreshCatalog().catch(error => {
          if (currentSession === session) toast(`游戏库刷新失败：${errorMessage(error)}`)
        })
      }
    } catch (error) {
      if (currentSession === session) catalog.taskError = `任务状态刷新失败：${errorMessage(error)}`
    } finally {
      if (currentSession === session) {
        taskPollTimer = undefined
        scheduleTaskPoll()
      }
    }
  }, 1000)
}

watch(activeTaskCount, scheduleTaskPoll)

export async function cancelScrapeJob(job: ScrapeJob) {
  if (!isAdmin.value || !isActiveJob(job) || catalog.cancellingJobs.includes(job.id)) return
  const currentSession = session
  catalog.cancellingJobs.push(job.id)
  try {
    await api.cancelScrapeJob(job.id)
    if (currentSession === session) toast('已请求取消刮削任务')
  } catch (error) {
    if (currentSession !== session) return
    catalog.cancellingJobs = catalog.cancellingJobs.filter(id => id !== job.id)
    toast(`取消刮削任务失败：${errorMessage(error)}`)
  }
}

export function refreshCatalog(): Promise<void> {
  if (!isAuthenticated.value) {
    clearCatalog()
    return Promise.resolve()
  }
  if (pendingRefresh) return pendingRefresh
  const currentSession = session
  pendingRefresh = (async () => {
    await refreshTaskState()
    if (currentSession !== session) return
    const overviewResult = isAdmin.value ? await api.adminOverview() : null
    if (currentSession !== session) return
    catalog.overview = overviewResult
    catalog.bootError = ''
    catalog.revision++
  })().finally(() => {
    if (currentSession === session) pendingRefresh = null
  })
  return pendingRefresh
}

let nextId = 0

export function toast(text: string) {
  const id = ++nextId
  catalog.toasts.push({ id, text })
  setTimeout(() => {
    catalog.toasts = catalog.toasts.filter(item => item.id !== id)
  }, 4000)
}

export function errorMessage(error: unknown) {
  return error instanceof Error ? error.message : '网络请求失败'
}
