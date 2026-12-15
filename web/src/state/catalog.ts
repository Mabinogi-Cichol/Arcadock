import { reactive, watch } from 'vue'
import { api, type Health, type Library } from '../api'
const key = 'arcadock.adminToken'
export const catalog = reactive<{ libraries: Library[]; health: Health | null; adminToken: string; remember: boolean; toasts: { id: number; text: string }[]; revision: number }>({ libraries: [], health: null, adminToken: sessionStorage.getItem(key) || '', remember: sessionStorage.getItem(key) !== null, toasts: [], revision: 0 })
watch(() => [catalog.adminToken, catalog.remember] as const, ([token, remember]) => { if (remember) sessionStorage.setItem(key, token); else sessionStorage.removeItem(key) })
export async function refreshCatalog() { const [libraries, health] = await Promise.all([api.libraries(), api.health()]); catalog.libraries = libraries.libraries; catalog.health = health; catalog.revision++ }
let nextId = 0
export function toast(text: string) { const id = ++nextId; catalog.toasts.push({ id, text }); setTimeout(() => { catalog.toasts = catalog.toasts.filter(t => t.id !== id) }, 4000) }
export function errorMessage(error: unknown) { return error instanceof Error ? error.message : '网络请求失败' }