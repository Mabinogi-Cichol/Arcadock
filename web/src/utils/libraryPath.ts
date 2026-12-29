import type { AdminLibraryPath } from '../api'

export function isPathOnline(path: AdminLibraryPath) {
  return path.exists && path.is_dir && path.readable
}
