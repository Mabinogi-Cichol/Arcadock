export type Slot = 'cover_p' | 'cover_wide' | 'hero' | 'logo' | 'icon'
export type Assets = Partial<Record<Slot, string>>
export type UserRole = 'admin' | 'user'
export type LibraryAccessMode = 'all' | 'selected'

export interface LibraryAccess {
  mode: LibraryAccessMode
  library_ids: string[]
}

export interface AuthUser {
  id: string
  username: string
  display_name: string
  role: UserRole
  disabled: boolean
  library_access: LibraryAccess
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

export interface Library {
  id: string
  name: string
  game_count: number
  path_count: number
  error_count: number
  total_size_bytes: number
  cover_url: string | null
  preview_covers: string[]
  scanning?: boolean
}

export interface ScanError {
  library_id: string
  item_id?: string
  path: string
  reason: string
}

export type ScanMode = 'auto' | 'flat' | 'fixed_depth'

export interface ScanConfig {
  mode: ScanMode
  depth?: number
  max_depth?: number
  exclude_patterns?: string[]
  use_standard_package_layout?: boolean
  component_subdirs?: string[]
  force_game_paths?: string[]
  force_category_paths?: string[]
}

export interface ScanPreviewItem {
  relative_path: string
  folder_name: string
  category_path: string[]
  matched_by: string
}

export interface ScanPreviewResult {
  total_games: number
  ignored_count: number
  truncated: boolean
  duration_ms: number
  items: ScanPreviewItem[]
  errors: ScanError[]
}

export interface AdminOverview {
  library_count: number
  game_count: number
  scanned_at: string
  etag: string
  scan_errors: ScanError[]
  config_mode: 'file' | 'single_repo'
  config_writable: boolean
  data_dir: string
  legacy_token_configured: boolean
}

export interface AdminLibraryPath {
  raw: string
  resolved: string
  exists: boolean
  is_dir: boolean
  readable: boolean
}

export interface AdminLibrary {
  id: string
  name: string
  game_count: number
  error_count: number
  total_size_bytes: number
  cover_url: string | null
  preview_covers: string[]
  scanning?: boolean
  paths: AdminLibraryPath[]
  scan?: ScanConfig
}

export interface AdminLibraries {
  config_mode: 'file' | 'single_repo'
  config_writable: boolean
  libraries: AdminLibrary[]
}

export interface LibraryMutationResponse extends AdminLibraries {
  library_count: number
  game_count: number
  scanned_at: string
  duration_ms: number
  etag: string
  scan_errors: ScanError[]
}

export interface LibraryRescanResponse {
  library: Library
  library_count: number
  game_count: number
  scanned_at: string
  duration_ms: number
  etag: string
  scan_errors: ScanError[]
}

export interface DirEntry {
  name: string
  path: string
  readable: boolean
}

export interface DirListing {
  current: string | null
  parent: string | null
  entries: DirEntry[]
}

export interface LibraryPayload {
  name: string
  paths: string[]
  scan?: ScanConfig
}

export interface Launch {
  exe: string | null
  working_dir: string
  args: string
}

export interface Proton {
  tool: string | null
  env: Record<string, string>
  launch_options: string
}

export interface Steam {
  tags: string[]
  proton: Proton
}

export interface Game {
  id: string
  library_id: string
  folder_name: string
  title: string
  version: string | null
  size_bytes: number
  file_count: number
  has_metadata: boolean
  tags: string[]
  assets: Assets
  category_path: string[]
}

export interface GameComponent {
  name: string
  kind?: string
  size_bytes: number
  file_count: number
}

export interface Detail extends Omit<Game, 'tags'> {
  source_kind: string
  sort_title: string
  summary: string | null
  download_url: string
  components: GameComponent[]
  launch: Launch
  steam: Steam
  external_ids: Record<string, string>
}

export interface Meta {
  title: string | null
  sort_title: string | null
  version: string | null
  summary: string | null
  launch: Launch
  steam: Steam
  external_ids: Record<string, string>
}

export interface Executable {
  path: string
  working_dir: string
}

export interface Rescan {
  library_count: number
  game_count: number
  scanned_at: string
  duration_ms: number
  etag: string
  scan_errors: ScanError[]
}

export class ApiError extends Error {
  constructor(
    public status: number,
    public code: string,
    message: string
  ) {
    super(message)
  }
}

const SKIP_UNAUTHORIZED_PATHS = new Set([
  '/auth/status',
  '/auth/login',
  '/auth/setup',
  '/auth/logout',
])

let unauthorizedHandler: (() => void) | null = null

export function setUnauthorizedHandler(handler: (() => void) | null) {
  unauthorizedHandler = handler
}

async function request<T>(path: string, options: RequestInit = {}): Promise<T> {
  const response = await fetch(`/api/v1${path}`, {
    ...options,
    credentials: 'same-origin',
  })
  if (!response.ok) {
    let error: { code?: string; message?: string } = {}
    try {
      error = (await response.json()).error || {}
    } catch {
      // 非 JSON 错误响应无结构化错误体
    }
    const apiError = new ApiError(
      response.status,
      error.code || 'HTTP_ERROR',
      error.message || response.statusText
    )
    const barePath = path.split('?')[0]
    if (response.status === 401 && !SKIP_UNAUTHORIZED_PATHS.has(barePath)) {
      unauthorizedHandler?.()
    }
    throw apiError
  }
  return response.json() as Promise<T>
}

const jsonHeaders = { 'Content-Type': 'application/json' }
const gamePath = (id: string) => `/admin/games/${encodeURIComponent(id)}`

export const api = {
  // 认证与个人接口
  authStatus: () => request<AuthStatusResponse>('/auth/status'),
  setup: (payload: SetupPayload) =>
    request<{ user: AuthUser }>('/auth/setup', {
      method: 'POST',
      headers: jsonHeaders,
      body: JSON.stringify(payload),
    }),
  login: (payload: LoginPayload) =>
    request<{ user: AuthUser }>('/auth/login', {
      method: 'POST',
      headers: jsonHeaders,
      body: JSON.stringify(payload),
    }),
  logout: () =>
    request<{ ok: boolean }>('/auth/logout', { method: 'POST' }),
  authMe: () => request<{ user: AuthUser }>('/auth/me'),
  changePassword: (payload: ChangePasswordPayload) =>
    request<{ ok: boolean }>('/auth/password', {
      method: 'PUT',
      headers: jsonHeaders,
      body: JSON.stringify(payload),
    }),

  // 游戏库浏览
  libraries: () => request<{ libraries: Library[] }>('/libraries'),
  games: (library = '', category?: string) => {
    const query = new URLSearchParams()
    if (library) query.set('library', library)
    if (category) query.set('category', category)
    return request<{ games: Game[] }>(query.size ? `/games?${query}` : '/games')
  },
  game: (id: string) => request<Detail>(`/games/${encodeURIComponent(id)}`),
  downloadUrl: (url: string, component?: string) =>
    component === undefined ? url : `${url}?component=${encodeURIComponent(component)}`,

  // 管理概览与游戏库管理
  adminOverview: () => request<AdminOverview>('/admin/overview'),
  adminLibraries: () => request<AdminLibraries>('/admin/libraries'),
  scanPreview: (paths: string[], scan: ScanConfig) =>
    request<ScanPreviewResult>('/admin/libraries/scan-preview', {
      method: 'POST',
      headers: jsonHeaders,
      body: JSON.stringify({ paths, scan }),
    }),
  createLibrary: (payload: LibraryPayload & { id?: string }) =>
    request<LibraryMutationResponse>('/admin/libraries', {
      method: 'POST',
      headers: jsonHeaders,
      body: JSON.stringify(payload),
    }),
  updateLibrary: (id: string, payload: LibraryPayload) =>
    request<LibraryMutationResponse>(`/admin/libraries/${encodeURIComponent(id)}`, {
      method: 'PUT',
      headers: jsonHeaders,
      body: JSON.stringify(payload),
    }),
  deleteLibrary: (id: string) =>
    request<LibraryMutationResponse>(`/admin/libraries/${encodeURIComponent(id)}`, {
      method: 'DELETE',
    }),
  rescanLibrary: (id: string) =>
    request<LibraryRescanResponse>(`/admin/libraries/${encodeURIComponent(id)}/rescan`, {
      method: 'POST',
    }),
  uploadLibraryCover: (id: string, file: File) =>
    request<{ cover_url: string }>(`/admin/libraries/${encodeURIComponent(id)}/cover`, {
      method: 'PUT',
      body: file,
    }),
  deleteLibraryCover: (id: string) =>
    request<{ cover_url: null }>(`/admin/libraries/${encodeURIComponent(id)}/cover`, {
      method: 'DELETE',
    }),
  listDirs: (path = '') =>
    request<DirListing>(`/admin/fs/dirs?path=${encodeURIComponent(path)}`),
  rescan: () => request<Rescan>('/admin/rescan', { method: 'POST' }),

  // 用户管理
  adminUsers: () => request<{ users: AdminUser[] }>('/admin/users'),
  createUser: (payload: CreateUserPayload) =>
    request<{ user: AdminUser }>('/admin/users', {
      method: 'POST',
      headers: jsonHeaders,
      body: JSON.stringify(payload),
    }),
  updateUser: (id: string, payload: UpdateUserPayload) =>
    request<{ user: AdminUser }>(`/admin/users/${encodeURIComponent(id)}`, {
      method: 'PUT',
      headers: jsonHeaders,
      body: JSON.stringify(payload),
    }),
  resetUserPassword: (id: string, new_password: string) =>
    request<{ ok: boolean }>(`/admin/users/${encodeURIComponent(id)}/reset-password`, {
      method: 'POST',
      headers: jsonHeaders,
      body: JSON.stringify({ new_password }),
    }),
  deleteUser: (id: string) =>
    request<{ ok: boolean }>(`/admin/users/${encodeURIComponent(id)}`, {
      method: 'DELETE',
    }),

  // 游戏元数据与资产
  executables: (id: string) =>
    request<{ executables: Executable[] }>(`${gamePath(id)}/executables`),
  saveMeta: (id: string, meta: Meta) =>
    request<Detail>(`${gamePath(id)}/meta`, {
      method: 'PUT',
      headers: jsonHeaders,
      body: JSON.stringify(meta),
    }),
  uploadAsset: (id: string, slot: Slot, file: File) =>
    request<{ assets: Assets }>(`${gamePath(id)}/assets/${slot}`, {
      method: 'PUT',
      body: file,
    }),
  deleteAsset: (id: string, slot: Slot) =>
    request<{ assets: Assets }>(`${gamePath(id)}/assets/${slot}`, {
      method: 'DELETE',
    }),
}
