import { api, type Library, type LibraryScanMode } from '../api'
import { refreshCatalog } from '../state/catalog'
import { scanAccepted } from '../state/tasks'
import { toast } from '../state/toast'
import { errorMessage } from '../utils/validation'

export function useLibraryActions() {
  async function scanAll() {
    const result = await api.rescan()
    await refreshCatalog()
    return result
  }

  async function scanLibrary(id: string, mode: { mode: LibraryScanMode }) {
    scanAccepted(await api.rescanLibrary(id, mode))
  }

  async function coverUpdated<T extends Pick<Library, 'cover_url'>>(
    target: { value: T | null },
    coverUrl: string | null,
    onError = (error: unknown) => toast(`刷新失败：${errorMessage(error)}`),
  ) {
    if (target.value) target.value = { ...target.value, cover_url: coverUrl }
    toast(coverUrl ? '游戏库封面已更新' : '已恢复自动拼贴封面')
    try {
      await refreshCatalog()
    } catch (error) {
      onError(error)
    }
  }

  return { scanAll, scanLibrary, coverUpdated }
}
