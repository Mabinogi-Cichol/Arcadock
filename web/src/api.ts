export type Slot = 'cover_p' | 'cover_wide' | 'hero' | 'logo' | 'icon'
export type Assets = Partial<Record<Slot, string>>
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

export interface SystemSettings {
  metadata_language: string
  metadata_fallback_language: string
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

export interface ScanProgress {
  processed: number
  total: number
  current_item?: string
}

export interface Library {
  id: string
  slug?: string
  name: string
  game_count: number
  path_count: number
  error_count: number
  total_size_bytes: number
  cover_url: string | null
  preview_covers: string[]
  scanning?: boolean
  scan_progress?: ScanProgress | null
}

export interface ScanError {
  library_id: string
  item_id?: string
  item_title?: string
  path: string
  reason: string
}

export type ScrapeMode = 'fill_missing' | 'replace_all'
export const scrapeModeLabels: Record<ScrapeMode, string> = {
  fill_missing: '仅补全缺失',
  replace_all: '全量覆盖',
}

export interface ScraperConfig {
  enabled: boolean
  providers: string[]
  default_mode: ScrapeMode
  language?: string | null
  fallback_language?: string | null
}

export const defaultScraperConfig: ScraperConfig = {
  enabled: true,
  providers: ['steam', 'vndb'],
  default_mode: 'fill_missing',
}

export interface PluginNetworkSettings {
  proxy_url: string
  request_timeout_secs: number
}

export type PluginSource = 'builtin' | 'external'
export type PluginCapability = 'metadata' | 'artwork'
export type PluginSettingValue = string | boolean
export type PluginPublicValue = PluginSettingValue | { has_value: boolean }
export interface PluginSettingSchema {
  key: string
  label: string
  type: 'string' | 'boolean' | 'select' | 'secret'
  default: PluginSettingValue | null
  description: string | null
  options: { value: string; label: string }[]
}
export interface PluginManifest {
  api_version: number
  id: string
  name: string
  version: string
  description: string | null
  author: string | null
  capabilities: PluginCapability[]
  external_id_key: string
  allowed_hosts: string[]
  settings: PluginSettingSchema[]
}
export interface PluginSettings {
  enabled: boolean
  values: Partial<Record<string, PluginPublicValue>>
}
export interface PluginInfo {
  manifest: PluginManifest
  source: PluginSource
  settings: PluginSettings
}
export interface PluginReport {
  plugins: PluginInfo[]
  errors: { id: string; source: PluginSource; message: string }[]
}
export interface PluginTestResult {
  ok: boolean
  message: string
  duration_ms: number
}
export interface ScrapeCandidate {
  id: string
  title: string
  plugin_id: string
  plugin_name: string
  subtitle: string | null
  thumb_url: string | null
  year: string | null
  confidence: number | null
  is_current?: boolean
  developers?: string[]
  publishers?: string[]
}
export interface ScrapeApplyResult {
  game: Detail
  updated_fields: string[]
  updated_assets: Slot[]
  warnings: string[]
}
export interface ScrapeAutoResult {
  status: 'succeeded' | 'unmatched' | 'failed'
  plugin_id?: string
  matched_id?: string
  game?: Detail
  warnings: string[]
}
export type ScrapeItemStatus = 'succeeded' | 'skipped' | 'unmatched' | 'failed'
export interface ScrapeJobItem {
  item_id: string
  item_title?: string
  status: ScrapeItemStatus
  warnings: string[]
}
export interface ScrapeJob {
  id: string
  library_id: string
  status: 'queued' | 'running' | 'completed' | 'cancelled' | 'failed'
  created_at: string
  total: number
  processed: number
}
export interface ScrapeJobDetail extends ScrapeJob {
  items: ScrapeJobItem[]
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
  slug?: string
  name: string
  game_count: number
  error_count: number
  total_size_bytes: number
  cover_url: string | null
  preview_covers: string[]
  scanning?: boolean
  scan_progress?: ScanProgress | null
  paths: AdminLibraryPath[]
  scan?: ScanConfig
  scraper: ScraperConfig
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

export type LibraryScanMode = 'incremental' | 'fill_missing' | 'replace_all'
export const libraryScanModeLabels: Record<LibraryScanMode, string> = {
  incremental: '增量扫描（扫描新增并补全未刮削游戏）',
  fill_missing: '补全缺失元数据（扫描目录并补全全库缺失项）',
  replace_all: '全量刷新元数据（扫描目录并覆盖全库元数据与封面）',
}

export interface LibraryRescanResponse {
  accepted: true
  library_id: string
  mode: LibraryScanMode
  scanning: true
  scrape_job_id?: string | null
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
  slug?: string
  paths: string[]
  scan?: ScanConfig
  scraper?: ScraperConfig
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

function sendJson<T>(path: string, method: 'POST' | 'PUT', payload: object) {
  return request<T>(path, { method, headers: jsonHeaders, body: JSON.stringify(payload) })
}

const pluginPath = (id: string) => `/admin/plugins/${encodeURIComponent(id)}`
const scrapeJobsPath = '/admin/scrape/jobs'
const scrapeJobPath = (id: string) => `${scrapeJobsPath}/${encodeURIComponent(id)}`

export const api = {
  getSystemSettings: () => request<SystemSettings>('/admin/settings'),
  updateSystemSettings: (payload: SystemSettings) =>
    sendJson<SystemSettings>('/admin/settings', 'PUT', payload),
  getPlugins: () => request<PluginReport & { network: PluginNetworkSettings }>('/admin/plugins'),
  updatePluginSettings: (payload: PluginNetworkSettings) =>
    sendJson<{ network: PluginNetworkSettings }>('/admin/plugins/settings', 'PUT', payload),
  updatePlugin: (id: string, payload: { enabled?: boolean; values?: Record<string, PluginSettingValue> }) =>
    sendJson<{ settings: PluginSettings }>(pluginPath(id), 'PUT', payload),
  testPlugin: (id: string) => request<PluginTestResult>(`${pluginPath(id)}/test`, { method: 'POST' }),
  reloadPlugins: () => request<PluginReport>('/admin/plugins/reload', { method: 'POST' }),
  scrapeSearch: (id: string, payload: { plugin_id?: string; query?: string }) =>
    sendJson<{
      query: string
      candidates: ScrapeCandidate[]
      errors: { plugin_id: string; plugin_name: string; message: string }[]
    }>(`${gamePath(id)}/scrape/search`, 'POST', payload),
  scrapeApply: (id: string, payload: { plugin_id: string; external_id: string; mode?: ScrapeMode; want_artwork?: boolean }) =>
    sendJson<ScrapeApplyResult>(`${gamePath(id)}/scrape/apply`, 'POST', payload),
  scrapeAuto: (id: string, payload: { plugin_id?: string; mode?: ScrapeMode }) =>
    sendJson<ScrapeAutoResult>(`${gamePath(id)}/scrape/auto`, 'POST', payload),
  startLibraryScrape: (id: string, payload: { mode?: ScrapeMode; plugin_ids?: string[] }) =>
    sendJson<{ job: ScrapeJobDetail }>(`/admin/libraries/${encodeURIComponent(id)}/scrape`, 'POST', payload),
  listScrapeJobs: () => request<{ jobs: ScrapeJob[] }>(scrapeJobsPath),
  getScrapeJob: (id: string) => request<{ job: ScrapeJobDetail }>(scrapeJobPath(id)),
  cancelScrapeJob: (id: string) => request<{ job: ScrapeJobDetail }>(`${scrapeJobPath(id)}/cancel`, { method: 'POST' }),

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
  updatePreferences: (payload: UserPreferences) =>
    sendJson<{ user: AuthUser }>('/auth/preferences', 'PUT', payload),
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
  rescanLibrary: (id: string, payload?: { mode?: LibraryScanMode }) =>
    payload
      ? sendJson<LibraryRescanResponse>(`/admin/libraries/${encodeURIComponent(id)}/rescan`, 'POST', payload)
      : request<LibraryRescanResponse>(`/admin/libraries/${encodeURIComponent(id)}/rescan`, {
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
