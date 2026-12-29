import { request, sendJson, adminGamePath } from './client'
import type { Detail, Slot } from './games'

const pluginPath = (id: string) => `/admin/plugins/${encodeURIComponent(id)}`
const scrapeJobsPath = '/admin/scrape/jobs'
const scrapeJobPath = (id: string) => `${scrapeJobsPath}/${encodeURIComponent(id)}`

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
  required?: boolean
  help_url?: string | null
  help_label?: string | null
  options: { value: string; label: string }[]
}
export interface IdPattern {
  prefix: string
  separators?: string[]
  include_prefix: boolean
}

export interface PluginManifest {
  api_version: number
  id: string
  name: string
  version: string
  description: string | null
  author: string | null
  capabilities: PluginCapability[]
  supported_platforms?: string[]
  external_id_key: string
  id_patterns?: IdPattern[]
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
  updated_screenshots?: number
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

export const pluginsApi = {
  getPlugins: () => request<PluginReport & { network: PluginNetworkSettings }>('/admin/plugins'),
  updatePluginSettings: (payload: { proxy_url?: string; request_timeout_secs: number }) =>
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
    }>(`${adminGamePath(id)}/scrape/search`, 'POST', payload),
  scrapeApply: (id: string, payload: { plugin_id: string; external_id: string; mode?: ScrapeMode; want_artwork?: boolean }) =>
    sendJson<ScrapeApplyResult>(`${adminGamePath(id)}/scrape/apply`, 'POST', payload),
  scrapeAuto: (id: string, payload: { plugin_id?: string; mode?: ScrapeMode }) =>
    sendJson<ScrapeAutoResult>(`${adminGamePath(id)}/scrape/auto`, 'POST', payload),
  startLibraryScrape: (id: string, payload: { mode?: ScrapeMode; plugin_ids?: string[] }) =>
    sendJson<{ job: ScrapeJobDetail }>(`/admin/libraries/${encodeURIComponent(id)}/scrape`, 'POST', payload),
  listScrapeJobs: () => request<{ jobs: ScrapeJob[] }>(scrapeJobsPath),
  getScrapeJob: (id: string) => request<{ job: ScrapeJobDetail }>(scrapeJobPath(id)),
  cancelScrapeJob: (id: string) => request<{ job: ScrapeJobDetail }>(`${scrapeJobPath(id)}/cancel`, { method: 'POST' }),
}
