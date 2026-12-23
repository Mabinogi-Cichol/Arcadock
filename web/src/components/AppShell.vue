<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { useContextMenu } from '../composables/useContextMenu'
import { useRoute, useRouter } from 'vue-router'
import FluentIcon from './FluentIcon.vue'
import ChangePasswordDialog from './ChangePasswordDialog.vue'
import TaskFloatWidget from './TaskFloatWidget.vue'
import type { ThemePreference } from '../api'
import { auth, isAdmin, logout, updatePreferences } from '../state/auth'
import { catalog, clearCatalog, refreshCatalog } from '../state/catalog'
import { errorMessage } from '../utils/validation'
import { toast } from '../state/toast'
import { applyTheme, restoreTheme, themePreference } from '../utils/theme'
import { libraryPath } from '../utils/slug'

const route = useRoute()
const router = useRouter()

const menuRef = ref<HTMLElement | null>(null)
const { openMenu, toggle, close: closeMenus } =
  useContextMenu<'account' | 'theme'>(target => Boolean(menuRef.value?.contains(target)))
const menuOpen = computed(() => openMenu.value === 'account')
const themeMenuOpen = computed(() => openMenu.value === 'theme')
const showChangePassword = ref(false)
const themeSaving = ref(false)
const themes: { value: ThemePreference; label: string; icon: string }[] = [
  { value: 'system', label: '跟随系统', icon: 'monitor' },
  { value: 'dark', label: '深色', icon: 'moon' },
  { value: 'light', label: '浅色', icon: 'sun' },
]
const currentThemeOption = computed(() =>
  themes.find(item => item.value === themePreference.value) ?? themes[0]
)

const isConsole = computed(() => route.path === '/console' || route.path.startsWith('/console/'))
const isDetailPage = computed(() => route.path.startsWith('/games/'))
const consoleTab = computed(() => {
  if (route.path.startsWith('/console/plugins') || route.query.tab === 'plugins') return 'plugins'
  const tab = route.query.tab
  if (tab === 'libraries') return 'libraries'
  if (tab === 'users') return 'users'
  if (tab === 'settings') return 'settings'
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

async function saveTheme(theme: ThemePreference) {
  closeMenus()
  const user = auth.user
  if (!user || themeSaving.value || theme === themePreference.value) return
  themeSaving.value = true
  applyTheme(theme, false)
  try {
    await updatePreferences({ theme })
  } catch (e) {
    if (auth.user === user) restoreTheme()
    toast('主题保存失败：' + errorMessage(e))
  } finally {
    themeSaving.value = false
  }
}

watch(() => route.fullPath, () => closeMenus())

async function openConsole() {
  closeMenus()
  await router.push('/console')
}

function openChangePassword() {
  closeMenus()
  showChangePassword.value = true
}

async function handleLogout() {
  closeMenus()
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
  refreshCatalog().then(() => { auth.bootError = '' }).catch(e => {
    auth.bootError = errorMessage(e)
  })
}

onMounted(() => {
  window.addEventListener('focus', focus)
  window.addEventListener('blur', blur)
  if (!document.hasFocus()) blur()
})

onUnmounted(() => {
  window.removeEventListener('focus', focus)
  window.removeEventListener('blur', blur)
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
            :to="{ path: '/console', query: { tab: 'settings' } }"
            :class="{ selected: consoleTab === 'settings' }"
          >
            <span><FluentIcon name="settings" /> 系统设置</span>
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
        <div class="theme-menu-anchor">
          <button
            type="button"
            class="topbar-icon-btn"
            :aria-label="`外观主题：${currentThemeOption.label}`"
            :title="`外观主题：${currentThemeOption.label}`"
            aria-haspopup="menu"
            :aria-expanded="themeMenuOpen"
            :disabled="themeSaving"
            @click="toggle('theme')"
          >
            <FluentIcon :name="currentThemeOption.icon" />
          </button>

          <Transition name="fade-scale">
            <div v-if="themeMenuOpen" class="theme-dropdown modal-surface" role="menu" aria-label="外观主题">
              <button
                v-for="{ value, label, icon } in themes"
                :key="value"
                type="button"
                class="dropdown-item theme-dropdown-item"
                role="menuitemradio"
                :aria-checked="themePreference === value"
                :disabled="themeSaving"
                @click="saveTheme(value)"
              >
                <span class="dropdown-item-label">
                  <FluentIcon :name="icon" />
                  <span>{{ label }}</span>
                </span>
                <FluentIcon v-if="themePreference === value" name="check" />
              </button>
            </div>
          </Transition>
        </div>

        <div class="avatar-menu-anchor">
          <button
            type="button"
            class="avatar-trigger"
            :aria-expanded="menuOpen"
            aria-haspopup="menu"
            :aria-label="`${displayName} 账户菜单`"
            @click="toggle('account')"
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

      <div v-if="auth.bootError" class="boot-error" role="alert">
        <span>服务连接失败：{{ auth.bootError }}</span>
        <button @click="retry">重试</button>
      </div>

      <slot />
    </main>

    <ChangePasswordDialog v-if="showChangePassword" @close="showChangePassword = false" />
    <TaskFloatWidget v-if="auth.user" />
  </div>
</template>

<style scoped>
.shell {
  min-height: 100vh; position: relative;
}
.sidebar {
  background: var(--sidebar-bg);
  border-right: 1px solid var(--stroke-subtle);
  transition: background-color var(--dur-normal) ease;
  position: fixed;
  inset: 0 auto 0 0;
  width: 240px;
  padding: 28px 14px 18px;
  display: flex;
  flex-direction: column;
  z-index: 5;
}
:root[data-window-inactive] .sidebar { background: var(--bg-mica); }
.brand {
  padding: 0 12px 35px;
}
.brand strong {
  font-size: 21px;
}
.brand small {
  display: block;
  color: var(--muted);
  margin: 8px 0 0 29px;
  font-size: 11px;
}
.nav-label {
  font-size: 10px;
  letter-spacing: .14em;
  font-weight: 700;
  color: var(--muted);
}
.nav-label {
  padding: 0 12px 10px;
}
.library-nav {
  display: flex;
  flex-direction: column;
  gap: 3px;
}
.library-nav a, .nav-item {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 11px 12px;
  border-radius: 8px;
  font-size: 13px;
}

.library-nav .selected {
  background: var(--accent-subtle);
}
.dot {
  display: inline-block;
  width: 6px;
  height: 6px;
  background: var(--attention-dot);
  border-radius: 50%;
}
.nav-bottom {
  margin-top: auto;
}
.nav-item {
  width: 100%;
  border: 0;
  background: transparent;
  text-align: left;
}
.main {
  margin-left: 240px;
  min-width: 0;
  position: relative;
}
@media(max-width:1023px) {
  .sidebar {
    position: relative;
    width: 100%;
    padding: 14px 18px;
    display: grid;
    grid-template-columns: 1fr auto;
  }
  .brand {
    padding: 0;
  }
  .brand small, .nav-label {
    display: none;
  }
  .nav-bottom {
    display: flex;
    grid-column: 2;
    grid-row: 1;
    margin: 0;
  }
  .nav-item {
    width: auto;
    font-size: 12px;
  }
  .library-nav {
    grid-column: 1 / -1;
    flex-direction: row;
    overflow-x: auto;
    margin-top: 14px;
    padding-bottom: 3px;
  }
  .library-nav a {
    white-space: nowrap;
    background: var(--bg);
  }
  .main {
    margin: 0;
  }
}
@media(max-width:560px) {
  .brand strong {
    font-size: 17px;
  }
  .nav-item {
    padding: 8px 5px;
  }
}
.brand strong, .library-nav a > span:first-child, .nav-item > span:first-child { display: inline-flex; align-items: center; gap: 9px; }
.library-nav a, .nav-item { position: relative; }
.library-nav a::before, .nav-item::before { content: ''; position: absolute; left: 0; top: 25%; width: 3px; height: 50%; border-radius: 3px; background: var(--accent); opacity: 0; transform: scaleY(.4); transition: transform 180ms var(--ease-out-fast), opacity 180ms var(--ease-out-fast); }
.library-nav a.selected::before, .nav-item.selected::before { opacity: 1; transform: scaleY(1); }
.nav-item.selected { background: var(--accent-subtle); }
@media (hover: hover) and (pointer: fine) {
  .library-nav a:hover, .nav-item:hover { background: var(--control-hover); }
}
.nav-item { background: transparent; box-shadow: none; }
@media (max-width:1023px) { .sidebar > .nav-item { grid-column: 1 / -1; } }

.topbar-actions {
  position: fixed;
  top: 18px;
  right: clamp(18px, 3vw, 32px);
  z-index: 15;
  display: inline-flex;
  align-items: center;
  gap: 8px;
  padding: 4px 6px;
  border-radius: 999px;
}

.topbar-actions::before {
  content: "";
  position: absolute;
  inset: 0;
  border-radius: inherit;
  background: var(--acrylic-bg);
  backdrop-filter: blur(20px) saturate(160%);
  border: 1px solid var(--stroke-subtle);
  box-shadow: var(--shadow);
  z-index: -1;
  pointer-events: none;
}

.topbar-actions.over-hero .topbar-icon-btn {
  background: transparent;
  border-color: transparent;
  box-shadow: none;
}

.avatar-menu-anchor {
  position: relative;
}

.avatar-trigger {
  height: 36px;
  padding: 2px 10px 2px 3px;
  border-radius: 999px;
  gap: 6px;
  background: var(--card-fill);
  border: 1px solid var(--stroke-subtle);
  color: var(--text-primary);
}

.topbar-actions.over-hero .avatar-trigger {
  background: transparent;
  border-color: transparent;
  box-shadow: none;
}

.avatar-circle {
  width: 28px;
  height: 28px;
  border-radius: 999px;
  background: var(--accent);
  color: var(--accent-text);
  font-size: 13px;
  font-weight: 700;
  display: inline-flex;
  align-items: center;
  justify-content: center;
}

.avatar-caret {
  width: 14px;
  height: 14px;
  color: var(--text-secondary);
}

.avatar-dropdown {
  position: absolute;
  top: calc(100% + 8px);
  right: 0;
  width: 240px;
  padding: 8px;
  border-radius: 12px;
  z-index: 25;
}

.avatar-dropdown-header {
  padding: 8px 10px 10px;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.avatar-dropdown-name {
  font-size: 14px;
  overflow-wrap: anywhere;
}

.avatar-dropdown-meta {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
}

.theme-menu-anchor {
  position: relative;
}

.theme-dropdown {
  position: absolute;
  top: calc(100% + 8px);
  right: 0;
  min-width: 148px;
  padding: 6px;
  border-radius: 10px;
  z-index: 60;
}

.theme-dropdown-item[aria-checked="true"] {
  color: var(--accent);
  background: var(--accent-subtle);
}

@media (hover: hover) and (pointer: fine) {
  .topbar-icon-btn:hover, .avatar-trigger:hover {
    background: var(--control-hover);
  }
}

@supports not (backdrop-filter: blur(1px)) {
  .topbar-actions::before {
    background: var(--acrylic-fallback);
  }
}

@media (prefers-reduced-transparency: reduce) {
  .topbar-actions::before {
    background: var(--acrylic-fallback);
    backdrop-filter: none;
  }
}

@media (max-width: 1023px) {
  .topbar-actions {
    top: 12px;
    right: 16px;
  }
  .sidebar-back {
    margin-top: 10px;
  }
}

.nav-group {
  margin-bottom: 18px;
}

.nav-label-spaced {
  margin-top: 4px;
}
.sidebar-back + .nav-label { margin-top: 18px; }
@media (max-width: 1023px) {
  .nav-group { margin-top: 6px; margin-bottom: 4px; }
  .library-nav { mask-image: linear-gradient(to right, currentColor calc(100% - 24px), transparent); padding-right: 24px; }
}
</style>
