import { request, sendJson } from './client'
import type { PluginCapability, IdPattern } from './plugins'

export interface SystemSettings {
  metadata_language: string
  metadata_fallback_language: string
}

export interface PlatformInfo {
  id: string
  name: string
  short_name: string
  family: string
}

export interface ServiceMeta {
  platforms: PlatformInfo[]
  languages: string[]
  default_plugins: string[]
  plugins: {
    id: string
    name: string
    enabled: boolean
    external_id_key: string
    capabilities: PluginCapability[]
    supported_platforms?: string[]
    id_patterns: IdPattern[]
  }[]
}

export const settingsApi = {
  getSystemSettings: () => request<SystemSettings>('/admin/settings'),
  updateSystemSettings: (payload: SystemSettings) =>
    sendJson<SystemSettings>('/admin/settings', 'PUT', payload),
  getMeta: () => request<ServiceMeta>('/meta'),
}
