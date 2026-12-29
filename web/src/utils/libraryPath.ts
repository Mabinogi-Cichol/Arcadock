import type { AdminLibraryPath } from '../api'

export function pathHealth(path: AdminLibraryPath): 'unknown' | 'online' | 'offline' {
  if (path.checked === false || path.status === 'unknown') return 'unknown'
  if (path.status) return path.status
  return path.exists && path.is_dir && path.readable ? 'online' : 'offline'
}

export function isPathOnline(path: AdminLibraryPath) { return pathHealth(path) === 'online' }
