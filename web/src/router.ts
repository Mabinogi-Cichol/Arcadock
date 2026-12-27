import { createRouter, createWebHistory } from 'vue-router'
import { auth, checkAuthStatus, isAdmin, isAuthenticated } from './state/auth'
import { toast } from './state/toast'
import { libraryPath } from './utils/slug'
import HomeView from './views/HomeView.vue'
import LibraryView from './views/LibraryView.vue'
import GameDetailView from './views/GameDetailView.vue'
import ConsoleView from './views/ConsoleView.vue'
import PluginDetailView from './views/PluginDetailView.vue'
import SetupView from './views/SetupView.vue'
import LoginView from './views/LoginView.vue'
import NotFoundView from './views/NotFoundView.vue'

function safeRedirect(target: unknown): string {
  if (typeof target !== 'string') return '/'
  if (!target.startsWith('/') || target.startsWith('//')) return '/'
  if (target === '/login' || target === '/setup') return '/'
  return target
}

const router = createRouter({
  history: createWebHistory(),
  scrollBehavior(to, from, savedPosition) {
    if (savedPosition) return savedPosition
    if (to.hash) return { el: to.hash }
    if (to.path !== from.path || !window.history.state?.replaced) return { top: 0 }
  },
  routes: [
    { path: '/setup', component: SetupView, meta: { bare: true } },
    { path: '/login', component: LoginView, meta: { bare: true } },
    { path: '/', component: HomeView },
    { path: '/all', name: 'all-games', component: LibraryView },
    { path: '/libraries/:slug', name: 'library', component: LibraryView },
    { path: '/games/:slug~:gameId', component: GameDetailView },
    { path: '/games/:gameId', component: GameDetailView },
    { path: '/console', component: ConsoleView },
    { path: '/console/plugins/:id', component: PluginDetailView },
    { path: '/ops', redirect: '/console' },
    { path: '/:pathMatch(.*)*', component: NotFoundView },
  ],
})

router.beforeEach(async to => {
  if (!auth.checked) {
    try {
      await checkAuthStatus()
    } catch {
      // 网络或服务不可达时放行，由 App.vue 顶层展示错误与重试按钮
      return true
    }
  }

  // 服务尚未初始化：强制进入 /setup
  if (!auth.initialized) {
    return to.path === '/setup' ? true : { path: '/setup', replace: true }
  }

  // 已初始化时不再允许停留在 /setup
  if (to.path === '/setup') {
    return { path: isAuthenticated.value ? '/' : '/login', replace: true }
  }

  // 未登录拦截至登录页并保留回跳路径
  if (!isAuthenticated.value) {
    if (to.path === '/login') return true
    return {
      path: '/login',
      query: { redirect: to.fullPath },
      replace: true,
    }
  }

  // 已登录访问登录页则安全跳回站内目标
  if (to.path === '/login') {
    return { path: safeRedirect(to.query.redirect), replace: true }
  }

  // 兼容旧链接 /?library=<id>
  if (to.path === '/' && typeof to.query.library === 'string' && to.query.library) {
    return { path: libraryPath({ id: to.query.library }), replace: true }
  }

  // 普通用户拦截控制台访问
  if ((to.path === '/console' || to.path.startsWith('/console/')) && !isAdmin.value) {
    toast('无权限访问控制台')
    return { path: '/', replace: true }
  }

  return true
})

export default router
