import { authApi } from './auth'
import { gamesApi } from './games'
import { librariesApi } from './libraries'
import { pluginsApi } from './plugins'
import { settingsApi } from './settings'

export { ApiError, setUnauthorizedHandler } from './client'
export * from './auth'
export * from './games'
export * from './libraries'
export * from './plugins'
export * from './settings'

export const api = {
  ...authApi,
  ...gamesApi,
  ...librariesApi,
  ...pluginsApi,
  ...settingsApi,
}
