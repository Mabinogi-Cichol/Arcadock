<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import FluentIcon from './FluentIcon.vue'
import ChangePasswordDialog from './ChangePasswordDialog.vue'
import TaskFloatWidget from './TaskFloatWidget.vue'
import { auth, isAdmin, logout } from '../state/auth'
import { catalog, clearCatalog, errorMessage, refreshCatalog, toast } from '../state/catalog'
import { isDarkTheme, toggleTheme } from '../utils/theme'
import { libraryPath } from '../utils/slug'

const route = useRoute()
const router = useRouter()

const menuOpen = ref(false)
const menuRef = ref<HTMLElement | null>(null)
const showChangePassword = ref(false)

const isConsole = computed(() => route.path === '/console' || route.path.startsWith('/console/'))
const isDetailPage = computed(() => route.path.startsWith('/games/'))
const consoleTab = computed(() => {
  if (route.path.startsWith('/console/plugins') || route.query.tab === 'plugins') return 'plugins'
  const tab = route.query.tab
  if (tab === 'libraries') return 'libraries'
  if (tab === 'users') return 'users'
  return 'overview'
})

const totalGames = computed(() => {
  if (isAdmin.value && catalog.overview) return catalog.overview.game_count
  return catalog.libraries.reduce((sum, lib) => sum + lib.game_count, 0)
})

const scanErrorCount = computed(() =>
  isAdmin.value ? catalog.overview?.scan_errors.length ?? 0 : 0
)

const displayName = computed(() => auth.user?.display_name || auth.user?.username || '用户')
const avatarInitial = computed(() => displayName.value.trim().slice(0, 1).toUpperCase() || '?')

function closeMenu() {
  menuOpen.value = false
}

function toggleMenu() {
  menuOpen.value = !menuOpen.value
}

function onPointerDown(event: PointerEvent) {
  if (!menuOpen.value) return
  if (menuRef.value && !menuRef.value.contains(event.target as Node)) {
    closeMenu()
  }
}

function onKeyDown(event: KeyboardEvent) {
  if (event.key === 'Escape' && menuOpen.value) {
    closeMenu()
  }
}

watch(() => route.fullPath, () => closeMenu())

async function openConsole() {
  closeMenu()
  await router.push('/console')
}

function openChangePassword() {
  closeMenu()
  showChangePassword.value = true
}

async function handleLogout() {
  closeMenu()
  try {
    await logout()
  } catch (e) {
    toast(`退出提示：${errorMessage(e)}`)
  } finally {
    clearCatalog()
    await router.replace('/login')
  }
}

function focus() {
  delete document.documentElement.dataset.windowInactive
}

function blur() {
  document.documentElement.dataset.windowInactive = ''
}

function retry() {
  refreshCatalog().catch(e => {
    catalog.bootError = errorMessage(e)
  })
}

onMounted(() => {
  window.addEventListener('focus', focus)
  window.addEventListener('blur', blur)
  document.addEventListener('pointerdown', onPointerDown)
  document.addEventListener('keydown', onKeyDown)
  if (!document.hasFocus()) blur()
})

onUnmounted(() => {
  window.removeEventListener('focus', focus)
  window.removeEventListener('blur', blur)
  document.removeEventListener('pointerdown', onPointerDown)
  document.removeEventListener('keydown', onKeyDown)
  focus()
})
</script>

<template>
  <div class="shell">
    <aside class="sidebar">
      <div class="brand">
        <strong><FluentIcon name="brand" /> Arcadock</strong>
        <small>自托管游戏库</small>
      </div>

      <template v-if="isConsole">
        <RouterLink to="/" class="nav-item sidebar-back">
          <span><FluentIcon name="back" /> 返回游戏库</span>
        </RouterLink>
        <div class="nav-label">控制台</div>
        <nav class="library-nav">
          <RouterLink
            :to="{ path: '/console', query: { tab: 'overview' } }"
            :class="{ selected: consoleTab === 'overview' }"
          >
            <span><FluentIcon name="dashboard" /> 系统概览</span>
            <span v-if="scanErrorCount" class="badge">{{ scanErrorCount }}</span>
          </RouterLink>
          <RouterLink
            :to="{ path: '/console', query: { tab: 'libraries' } }"
            :class="{ selected: consoleTab === 'libraries' }"
          >
            <span><FluentIcon name="folder" /> 游戏库管理</span>
          </RouterLink>
          <RouterLink
            :to="{ path: '/console', query: { tab: 'plugins' } }"
            :class="{ selected: consoleTab === 'plugins' }"
          >
            <span><FluentIcon name="puzzle" /> 插件</span>
          </RouterLink>
          <RouterLink
            :to="{ path: '/console', query: { tab: 'users' } }"
            :class="{ selected: consoleTab === 'users' }"
          >
            <span><FluentIcon name="users" /> 用户管理</span>
          </RouterLink>
        </nav>
      </template>

      <template v-else>
        <div class="nav-label">浏览</div>
        <nav class="library-nav nav-group">
          <RouterLink
            to="/"
            :class="{ selected: route.path === '/' }"
          >
            <span><FluentIcon name="home" /> 主页</span>
          </RouterLink>
          <RouterLink
            to="/all"
            :class="{ selected: route.path === '/all' }"
          >
            <span><FluentIcon name="all" /> 全部游戏</span>
            <span>{{ catalog.libraries.length || isAdmin ? totalGames : '—' }}</span>
          </RouterLink>
        </nav>

        <div class="nav-label nav-label-spaced">游戏库</div>
        <nav class="library-nav">
          <RouterLink
            v-for="lib in catalog.libraries"
            :key="lib.id"
            :to="libraryPath(lib)"
            :class="{ selected: route.name === 'library' && (route.params.slug === lib.slug || route.params.slug === lib.id) }"
          >
            <span>
              <FluentIcon name="library" />
              {{ lib.name }}
              <i v-if="isAdmin && lib.error_count" class="dot"></i>
            </span>
            <span>{{ lib.game_count }}</span>
          </RouterLink>
        </nav>
      </template>
    </aside>

    <main class="main">
      <div
        v-if="auth.user"
        ref="menuRef"
        class="topbar-actions"
        :class="{ 'over-hero': isDetailPage }"
      >
        <button
          type="button"
          class="topbar-icon-btn"
          :aria-label="isDarkTheme ? '切换浅色主题' : '切换深色主题'"
          :title="isDarkTheme ? '切换浅色主题' : '切换深色主题'"
          @click="toggleTheme"
        >
          <FluentIcon :name="isDarkTheme ? 'sun' : 'moon'" />
        </button>

        <div class="avatar-menu-anchor">
          <button
            type="button"
            class="avatar-trigger"
            :aria-expanded="menuOpen"
            aria-haspopup="menu"
            :aria-label="`${displayName} 账户菜单`"
            @click="toggleMenu"
          >
            <span class="avatar-circle" aria-hidden="true">{{ avatarInitial }}</span>
            <FluentIcon name="chevron-down" class="avatar-caret" />
          </button>

          <Transition name="fade-scale">
            <div v-if="menuOpen" class="avatar-dropdown modal-surface" role="menu">
              <div class="avatar-dropdown-header">
                <strong class="avatar-dropdown-name">{{ displayName }}</strong>
                <div class="avatar-dropdown-meta">
                  <span class="muted small">@{{ auth.user.username }}</span>
                  <span :class="['role-badge', isAdmin ? 'badge-admin' : 'badge-user']">
                    {{ isAdmin ? '超级管理员' : '普通用户' }}
                  </span>
                </div>
              </div>

              <div class="dropdown-divider"></div>

              <RouterLink to="/settings" class="button dropdown-item" role="menuitem" @click="closeMenu">
                <span class="dropdown-item-label">
                  <FluentIcon name="settings" />
                  <span>个人设置</span>
                </span>
              </RouterLink>

              <button
                v-if="isAdmin && !isConsole"
                type="button"
                class="dropdown-item"
                role="menuitem"
                @click="openConsole"
              >
                <span class="dropdown-item-label">
                  <FluentIcon name="settings" />
                  <span>控制台</span>
                </span>
                <span v-if="scanErrorCount" class="badge">{{ scanErrorCount }}</span>
              </button>

              <button
                type="button"
                class="dropdown-item"
                role="menuitem"
                @click="openChangePassword"
              >
                <span class="dropdown-item-label">
                  <FluentIcon name="key" />
                  <span>修改密码</span>
                </span>
              </button>

              <div class="dropdown-divider"></div>

              <button
                type="button"
                class="dropdown-item dropdown-item-danger"
                role="menuitem"
                @click="handleLogout"
              >
                <span class="dropdown-item-label">
                  <FluentIcon name="logout" />
                  <span>退出登录</span>
                </span>
              </button>
            </div>
          </Transition>
        </div>
      </div>

      <div v-if="catalog.bootError" class="boot-error" role="alert">
        <span>服务连接失败：{{ catalog.bootError }}</span>
        <button @click="retry">重试</button>
      </div>

      <slot />
    </main>

    <ChangePasswordDialog v-if="showChangePassword" @close="showChangePassword = false" />
    <TaskFloatWidget v-if="auth.user" />
  </div>
</template>
