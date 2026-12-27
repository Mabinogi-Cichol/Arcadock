import { request, sendJson, adminGamePath } from './client'

export type Slot = 'cover_p' | 'cover_wide' | 'hero' | 'logo' | 'icon'
export type Assets = Partial<Record<Slot, string>>
export interface ScreenshotAsset { id: string; url: string }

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
  source_kind?: 'directory' | 'archive' | 'rom' | string
  platform?: string | null
  platform_override?: string | null
  rom_format?: string
  archive_format?: string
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
  screenshots: ScreenshotAsset[]
  source_kind: NonNullable<Game['source_kind']>
  source_file_name?: string
  sort_title: string
  summary: string | null
  download_url: string
  components: GameComponent[]
  launch: Launch
  steam: Steam
  external_ids: Record<string, string>
}

export interface Meta extends Pick<Game, 'platform' | 'platform_override' | 'rom_format' | 'source_kind'> {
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

export const gamesApi = {
  games: (library = '', category?: string) => {
    const query = new URLSearchParams()
    if (library) query.set('library', library)
    if (category) query.set('category', category)
    return request<{ games: Game[] }>(query.size ? `/games?${query}` : '/games')
  },
  game: (id: string) => request<Detail>(`/games/${encodeURIComponent(id)}`),
  downloadUrl: (url: string, component?: string) =>
    component === undefined ? url : `${url}?component=${encodeURIComponent(component)}`,
  executables: (id: string) =>
    request<{ executables: Executable[] }>(`${adminGamePath(id)}/executables`),
  saveMeta: (id: string, meta: Meta) =>
    sendJson<Detail>(`${adminGamePath(id)}/meta`, 'PUT', meta),
  uploadAsset: (id: string, slot: Slot, file: File) =>
    request<{ assets: Assets }>(`${adminGamePath(id)}/assets/${slot}`, {
      method: 'PUT',
      body: file,
    }),
  deleteAsset: (id: string, slot: Slot) =>
    request<{ assets: Assets }>(`${adminGamePath(id)}/assets/${slot}`, {
      method: 'DELETE',
    }),
  uploadScreenshot: (id: string, file: File) =>
    request<{ screenshots: ScreenshotAsset[] }>(`${adminGamePath(id)}/screenshots`, {
      method: 'POST',
      body: file,
    }),
  deleteScreenshot: (id: string, screenshotId: string) =>
    request<{ screenshots: ScreenshotAsset[] }>(`${adminGamePath(id)}/screenshots/${encodeURIComponent(screenshotId)}`, {
      method: 'DELETE',
    }),
}
