<script setup lang="ts">
import { computed, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import AppShell from './components/AppShell.vue'
import ToastHost from './components/ToastHost.vue'
import { setUnauthorizedHandler } from './api'
import { auth, checkAuthStatus, clearAuth, isAuthenticated } from './state/auth'
import { catalog, clearCatalog, refreshCatalog, refreshOverview } from './state/catalog'
import { errorMessage } from './utils/validation'
import { toast } from './state/toast'
import { clearServiceMeta, loadServiceMeta } from './state/meta'
import { useTaskPolling } from './state/tasks'
import './utils/theme'

useTaskPolling(refreshOverview)

const route = useRoute()
const router = useRouter()

const isBare = computed(() => Boolean(route.meta.bare))

setUnauthorizedHandler(() => {
  const wasAuthenticated = isAuthenticated.value
  const currentPath = route.fullPath
  clearAuth()
  clearCatalog()
  if (wasAuthenticated) {
    toast('登录已失效，请重新登录')
  }
  if (route.path !== '/login' && route.path !== '/setup') {
    router.replace({
      path: '/login',
      query: currentPath && currentPath !== '/' ? { redirect: currentPath } : undefined,
    })
  }
})

async function retryBoot() {
  try {
    await checkAuthStatus()
    if (!auth.initialized) {
      await router.replace('/setup')
      return
    }
    if (!isAuthenticated.value) {
      await router.replace('/login')
      return
    }
    await refreshCatalog()
    auth.bootError = ''
    if (route.path === '/login' || route.path === '/setup') {
      await router.replace('/')
    }
  } catch (e) {
    auth.bootError = errorMessage(e)
  }
}

watch(
  isAuthenticated,
  async (authed, _, onCleanup) => {
    if (!authed) {
      clearServiceMeta()
      return
    }
    void loadServiceMeta()
    let current = true
    onCleanup(() => { current = false })
    if (!catalog.libraries.length && !catalog.overview) {
      try {
        await refreshCatalog()
        if (current) auth.bootError = ''
      } catch (e) {
        if (current) auth.bootError = errorMessage(e)
      }
    }
  },
  { immediate: true }
)
</script>

<template>
  <div v-if="isBare && auth.bootError" class="boot-error" role="alert">
    <span>服务连接失败：{{ auth.bootError }}</span>
    <button @click="retryBoot">重试</button>
  </div>

  <template v-if="isBare">
    <RouterView v-slot="{ Component }">
      <Transition name="page-fade" mode="out-in">
        <component :is="Component" />
      </Transition>
    </RouterView>
  </template>
  <AppShell v-else>
    <RouterView v-slot="{ Component }">
      <Transition name="page-fade" mode="out-in">
        <KeepAlive :include="['HomeView', 'LibraryView']">
          <component :is="Component" />
        </KeepAlive>
      </Transition>
    </RouterView>
  </AppShell>

  <ToastHost />
</template>
