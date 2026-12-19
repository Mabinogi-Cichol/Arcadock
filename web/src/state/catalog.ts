import { reactive } from 'vue'
import { api, type AdminOverview, type Library } from '../api'
import { isAdmin, isAuthenticated } from './auth'

export interface ToastItem {
  id: number
  text: string
}

export const catalog = reactive<{
  bootError: string
  libraries: Library[]
  overview: AdminOverview | null
  toasts: ToastItem[]
  revision: number
}>({
  bootError: '',
  libraries: [],
  overview: null,
  toasts: [],
  revision: 0,
})

let scanPollTimer: number | undefined

function stopScanPoll() {
  if (scanPollTimer !== undefined) {
    window.clearTimeout(scanPollTimer)
    scanPollTimer = undefined
  }
}

function scheduleScanPollIfNeeded() {
  stopScanPoll()
  if (!isAuthenticated.value) return
  if (catalog.libraries.some(lib => lib.scanning)) {
    scanPollTimer = window.setTimeout(() => {
      scanPollTimer = undefined
      refreshCatalog().catch(() => {
        // 静默重试：后台扫描期间偶发网络抖动不影响界面
      })
    }, 2000)
  }
}

export function clearCatalog() {
  stopScanPoll()
  catalog.libraries = []
  catalog.overview = null
  catalog.bootError = ''
  catalog.revision++
}

let pendingRefresh: Promise<void> | null = null

export function refreshCatalog(): Promise<void> {
  if (!isAuthenticated.value) {
    clearCatalog()
    return Promise.resolve()
  }
  if (pendingRefresh) return pendingRefresh
  pendingRefresh = (async () => {
    const [librariesResult, overviewResult] = await Promise.all([
      api.libraries(),
      isAdmin.value ? api.adminOverview() : Promise.resolve(null),
    ])
    catalog.libraries = librariesResult.libraries
    catalog.overview = overviewResult
    catalog.bootError = ''
    catalog.revision++
    scheduleScanPollIfNeeded()
  })().finally(() => {
    pendingRefresh = null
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
