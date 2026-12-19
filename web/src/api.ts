export type Slot = 'cover_p' | 'cover_wide' | 'hero' | 'logo' | 'icon'
export type Assets = Partial<Record<Slot, string>>
export interface Library { id: string; name: string; game_count: number; path_count: number; error_count: number }
export interface ScanError { library_id: string; item_id?: string; path: string; reason: string }
export interface Health { status: string; library_count: number; game_count: number; scanned_at: string; etag: string; scan_errors: ScanError[] }
export interface Launch { exe: string | null; working_dir: string; args: string }
export interface Proton { tool: string | null; env: Record<string, string>; launch_options: string }
export interface Steam { tags: string[]; proton: Proton }
export interface Game { id: string; library_id: string; folder_name: string; title: string; version: string | null; size_bytes: number; file_count: number; has_metadata: boolean; tags: string[]; assets: Assets }
export interface Detail extends Omit<Game, 'tags'> { source_kind: string; sort_title: string; summary: string | null; download_url: string; launch: Launch; steam: Steam; external_ids: Record<string, string> }
export interface Meta { title: string | null; sort_title: string | null; version: string | null; summary: string | null; launch: Launch; steam: Steam; external_ids: Record<string, string> }
export interface Executable { path: string; working_dir: string }
export interface Rescan extends Health { duration_ms: number }
export class ApiError extends Error { constructor(public status: number, public code: string, message: string) { super(message) } }
async function request<T>(path: string, options: RequestInit = {}): Promise<T> {
  const response = await fetch(`/api/v1${path}`, options)
  if (!response.ok) {
    let error: { code?: string; message?: string } = {}
    try { error = (await response.json()).error || {} } catch { /* Non-JSON HTTP errors have no error body. */ }
    throw new ApiError(response.status, error.code || 'HTTP_ERROR', error.message || response.statusText)
  }
  return response.json() as Promise<T>
}
const auth = (token: string) => ({ Authorization: `Bearer ${token}` })
const gamePath = (id: string) => `/admin/games/${encodeURIComponent(id)}`
export const api = {
  libraries: () => request<{ libraries: Library[] }>('/libraries'),
  health: () => request<Health>('/health'),
  games: (library = '') => request<{ games: Game[] }>(`/games${library ? `?library=${encodeURIComponent(library)}` : ''}`),
  game: (id: string) => request<Detail>(`/games/${encodeURIComponent(id)}`),
  rescan: (token: string) => request<Rescan>('/admin/rescan', { method: 'POST', headers: auth(token) }),
  executables: (id: string, token: string) => request<{ executables: Executable[] }>(`${gamePath(id)}/executables`, { headers: auth(token) }),
  saveMeta: (id: string, token: string, meta: Meta) => request<Detail>(`${gamePath(id)}/meta`, { method: 'PUT', headers: { ...auth(token), 'Content-Type': 'application/json' }, body: JSON.stringify(meta) }),
  uploadAsset: (id: string, slot: Slot, token: string, file: File) => request<{ assets: Assets }>(`${gamePath(id)}/assets/${slot}`, { method: 'PUT', headers: auth(token), body: file }),
  deleteAsset: (id: string, slot: Slot, token: string) => request<{ assets: Assets }>(`${gamePath(id)}/assets/${slot}`, { method: 'DELETE', headers: auth(token) })
}