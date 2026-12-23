import { reactive } from 'vue'
import { api, type AdminOverview, type Library } from '../api'
import { isAdmin, isAuthenticated } from './auth'
import { clearTasks, refreshTaskState } from './tasks'

export const catalog = reactive({
  libraries: [] as Library[],
  overview: null as AdminOverview | null,
  revision: 0,
})

let session = 0
let pendingRefresh: Promise<void> | null = null
let pendingOverview: Promise<void> | null = null

export function clearCatalog() {
  session++
  pendingRefresh = null
  pendingOverview = null
  clearTasks()
  catalog.libraries = []
  catalog.overview = null
  catalog.revision++
}

export function refreshOverview(): Promise<void> {
  if (pendingOverview) return pendingOverview
  const currentSession = session
  pendingOverview = (async () => {
    const overview = isAdmin.value ? await api.adminOverview() : null
    if (currentSession === session) {
      catalog.overview = overview
      catalog.revision++
    }
  })().finally(() => {
    if (currentSession === session) pendingOverview = null
  })
  return pendingOverview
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
    if (currentSession === session) await refreshOverview()
  })().finally(() => {
    if (currentSession === session) pendingRefresh = null
  })
  return pendingRefresh
}
