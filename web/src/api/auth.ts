import { request, sendJson } from './client'

export type UserRole = 'admin' | 'user'
export type LibraryAccessMode = 'all' | 'selected'

export interface LibraryAccess {
  mode: LibraryAccessMode
  library_ids: string[]
}

export type ThemePreference = 'system' | 'dark' | 'light'

export interface UserPreferences {
  theme: ThemePreference
}

export interface AuthUser {
  id: string
  username: string
  display_name: string
  role: UserRole
  disabled: boolean
  library_access: LibraryAccess
  preferences: UserPreferences
  created_at: string
  updated_at: string
}

export interface AdminUser extends AuthUser {
  active_session_count: number
}

export interface AuthStatusResponse {
  initialized: boolean
  authenticated: boolean
  user: AuthUser | null
}

export interface SetupPayload {
  username: string
  display_name?: string
  password: string
}

export interface LoginPayload {
  username: string
  password: string
  remember_me?: boolean
}

export interface ChangePasswordPayload {
  current_password: string
  new_password: string
}

export interface CreateUserPayload {
  username: string
  display_name?: string
  password: string
  role: UserRole
  disabled?: boolean
  library_access: LibraryAccess
}

export interface UpdateUserPayload {
  display_name?: string
  role: UserRole
  disabled: boolean
  library_access: LibraryAccess
}

export const authApi = {
  authStatus: () => request<AuthStatusResponse>('/auth/status'),
  setup: (payload: SetupPayload) =>
    sendJson<{ user: AuthUser }>('/auth/setup', 'POST', payload),
  login: (payload: LoginPayload) =>
    sendJson<{ user: AuthUser }>('/auth/login', 'POST', payload),
  logout: () =>
    request<{ ok: boolean }>('/auth/logout', { method: 'POST' }),
  authMe: () => request<{ user: AuthUser }>('/auth/me'),
  updatePreferences: (payload: UserPreferences) =>
    sendJson<{ user: AuthUser }>('/auth/preferences', 'PUT', payload),
  changePassword: (payload: ChangePasswordPayload) =>
    sendJson<{ ok: boolean }>('/auth/password', 'PUT', payload),
  adminUsers: () => request<{ users: AdminUser[] }>('/admin/users'),
  createUser: (payload: CreateUserPayload) =>
    sendJson<{ user: AdminUser }>('/admin/users', 'POST', payload),
  updateUser: (id: string, payload: UpdateUserPayload) =>
    sendJson<{ user: AdminUser }>(`/admin/users/${encodeURIComponent(id)}`, 'PUT', payload),
  resetUserPassword: (id: string, new_password: string) =>
    sendJson<{ ok: boolean }>(`/admin/users/${encodeURIComponent(id)}/reset-password`, 'POST', { new_password }),
  deleteUser: (id: string) =>
    request<{ ok: boolean }>(`/admin/users/${encodeURIComponent(id)}`, {
      method: 'DELETE',
    }),
}
