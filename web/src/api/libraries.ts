import { request, sendJson } from './client'
import type { ScraperConfig } from './plugins'

export interface ScanProgress {
  phase?: 'discovering' | 'scanning'
  scanned_dirs?: number
  discovered_games?: number
  cancelling?: boolean
  processed: number
  total: number
  current_item?: string
}

interface LibraryContent {
  content_type?: 'pc' | 'rom'
  platform?: string | null
}

export interface Library extends LibraryContent {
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

export type ScanMode = 'auto' | 'flat' | 'fixed_depth'

export interface ScanConfig {
  mode: ScanMode
  include_archives?: boolean
  depth?: number
  max_depth?: number
  exclude_patterns?: string[]
  use_standard_package_layout?: boolean
  component_subdirs?: string[]
  force_game_paths?: string[]
  force_category_paths?: string[]
}

export interface ScanPreviewRequest extends LibraryContent {
  paths: string[]
  scan: ScanConfig
}

export interface ScanPreviewItem extends LibraryContent {
  relative_path: string
  source_kind?: 'directory' | 'archive' | 'rom' | string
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
  checked?: boolean
  status?: 'online' | 'offline' | 'unknown'
  raw: string
  resolved: string
  exists: boolean
  is_dir: boolean
  readable: boolean
}

export interface AdminLibrary extends LibraryContent {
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

export interface LibraryPayload extends LibraryContent {
  name: string
  slug?: string
  paths: string[]
  scan?: ScanConfig
  scraper?: ScraperConfig
}

export interface Rescan {
  library_count: number
  game_count: number
  scanned_at: string
  duration_ms: number
  etag: string
  scan_errors: ScanError[]
}

export const librariesApi = {
  libraries: () => request<{ libraries: Library[] }>('/libraries'),
  adminOverview: () => request<AdminOverview>('/admin/overview'),
  adminLibraries: () => request<AdminLibraries>('/admin/libraries'),
  adminLibrariesHealth: () => request<{ libraries: Array<{ id: string; paths: AdminLibraryPath[] }> }>('/admin/libraries/health'),
  cancelLibraryScan: (id: string) => request<{ library_id: string; scanning: boolean; cancelling: boolean }>(`/admin/libraries/${encodeURIComponent(id)}/scan/cancel`, { method: 'POST' }),
  scanPreview: (paths: string[], scan: ScanConfig, content?: LibraryContent) =>
    sendJson<ScanPreviewResult>('/admin/libraries/scan-preview', 'POST', { paths, scan, ...content } satisfies ScanPreviewRequest),
  createLibrary: (payload: LibraryPayload & { id?: string }) =>
    sendJson<LibraryMutationResponse>('/admin/libraries', 'POST', payload),
  updateLibrary: (id: string, payload: LibraryPayload) =>
    sendJson<LibraryMutationResponse>(`/admin/libraries/${encodeURIComponent(id)}`, 'PUT', payload),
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
}
