import { computed, shallowRef } from 'vue'
import { api, type ServiceMeta } from '../api'
import { isAuthenticated } from './auth'

export const serviceMeta = shallowRef<ServiceMeta | null>(null)
export const platforms = computed(() => serviceMeta.value?.platforms ?? [])
let pending: Promise<ServiceMeta | null> | undefined

export function clearServiceMeta() {
  pending = undefined
  serviceMeta.value = null
}

export function refreshServiceMeta(): Promise<ServiceMeta | null> {
  if (!isAuthenticated.value) return Promise.resolve(null)
  const request: Promise<ServiceMeta | null> = api.getMeta().then(data => {
    if (pending === request && isAuthenticated.value) serviceMeta.value = data
    return pending === request ? data : null
  }).catch(() => null)
  pending = request
  return request
}

export function loadServiceMeta(): Promise<ServiceMeta | null> {
  return pending ?? refreshServiceMeta()
}
