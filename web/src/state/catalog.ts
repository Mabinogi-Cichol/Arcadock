import { reactive, watch } from 'vue'
import { api, type Health, type Library, type AdminSession } from '../api'
const key = 'arcadock.adminToken'
export const catalog = reactive<{ adminEnabled: boolean | null; adminVerified: boolean; adminSession: AdminSession | null; bootError: string; libraries: Library[]; health: Health | null; adminToken: string; remember: boolean; toasts: { id: number; text: string }[]; revision: number }>({ adminEnabled: null, adminVerified: false, adminSession: null, bootError: '', libraries: [], health: null, adminToken: sessionStorage.getItem(key) || '', remember: sessionStorage.getItem(key) !== null, toasts: [], revision: 0 })
watch(() => [catalog.adminToken, catalog.remember] as const, ([token, remember]) => { if (remember && token) sessionStorage.setItem(key, token); else sessionStorage.removeItem(key) })
export async function refreshCatalog() { const [libraries, health] = await Promise.all([api.libraries(), api.health()]); catalog.libraries = libraries.libraries; catalog.health = health; catalog.adminEnabled = health.admin_enabled; catalog.bootError = ''; catalog.revision++ }
let nextId = 0
export function toast(text: string) { const id = ++nextId; catalog.toasts.push({ id, text }); setTimeout(() => { catalog.toasts = catalog.toasts.filter(t => t.id !== id) }, 4000) }
export function errorMessage(error: unknown) { return error instanceof Error ? error.message : '网络请求失败' }
export async function verifyAdminToken(token = catalog.adminToken): Promise<boolean> {
  catalog.adminVerified = false
  catalog.adminSession = null
  try {
    const session = await api.adminSession(token)
    catalog.adminToken = token
    catalog.adminSession = session
    catalog.adminVerified = true
    return true
  } catch (error) {
    throw new Error(error instanceof Error && 'status' in error && error.status === 401 ? '管理员令牌无效，请检查后重试。' : errorMessage(error))
  }
}
export function lockAdmin() {
  catalog.adminToken = ''
  sessionStorage.removeItem(key)
  catalog.adminVerified = false
  catalog.adminSession = null
}
