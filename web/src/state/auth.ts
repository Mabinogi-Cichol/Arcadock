import { computed, reactive } from 'vue'
import {
  api,
  type AuthUser,
  type ChangePasswordPayload,
  type LoginPayload,
  type SetupPayload,
} from '../api'

export const auth = reactive<{
  checked: boolean
  initialized: boolean
  user: AuthUser | null
  bootError: string
}>({
  checked: false,
  initialized: true,
  user: null,
  bootError: '',
})

export const isAuthenticated = computed(() => auth.user !== null)
export const isAdmin = computed(() => auth.user?.role === 'admin')

export function clearAuth() {
  auth.user = null
}

export async function checkAuthStatus(): Promise<void> {
  try {
    const status = await api.authStatus()
    auth.initialized = status.initialized
    auth.user = status.authenticated ? status.user : null
    auth.bootError = ''
  } catch (error) {
    auth.bootError = error instanceof Error ? error.message : '无法连接服务端'
    throw error
  } finally {
    auth.checked = true
  }
}

export async function setup(payload: SetupPayload): Promise<AuthUser> {
  const result = await api.setup(payload)
  auth.initialized = true
  auth.user = result.user
  auth.checked = true
  auth.bootError = ''
  return result.user
}

export async function login(payload: LoginPayload): Promise<AuthUser> {
  const result = await api.login(payload)
  auth.initialized = true
  auth.user = result.user
  auth.checked = true
  auth.bootError = ''
  return result.user
}

export async function logout(): Promise<void> {
  try {
    await api.logout()
  } finally {
    clearAuth()
  }
}

export async function changePassword(payload: ChangePasswordPayload): Promise<void> {
  await api.changePassword(payload)
}
