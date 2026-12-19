<script setup lang="ts">
import { ref, onMounted, onUnmounted } from 'vue'
import FluentIcon from './FluentIcon.vue'
import { catalog, errorMessage, refreshCatalog } from '../state/catalog'
const saved = localStorage.getItem('arcadock.theme')
const dark = ref(saved === 'dark' || (saved !== 'light' && !window.matchMedia('(prefers-color-scheme: light)').matches))
function applyTheme() { document.documentElement.dataset.theme = dark.value ? 'dark' : 'light'; localStorage.setItem('arcadock.theme', dark.value ? 'dark' : 'light') }
applyTheme()
function focus() { delete document.documentElement.dataset.windowInactive }
function blur() { document.documentElement.dataset.windowInactive = '' }
function retry() { refreshCatalog().catch(e => { catalog.bootError = errorMessage(e) }) }
onMounted(() => { window.addEventListener('focus', focus); window.addEventListener('blur', blur); if (!document.hasFocus()) blur() })
onUnmounted(() => { window.removeEventListener('focus', focus); window.removeEventListener('blur', blur); focus() })
</script>
<template>
  <div class="shell">
    <aside class="sidebar">
      <div class="brand"><strong><FluentIcon name="brand" /> Arcadock</strong><small>自托管游戏库</small></div>
      <template v-if="$route.path === '/console'">
        <RouterLink to="/" class="nav-item"><span><FluentIcon name="back" /> 返回游戏库</span></RouterLink>
        <div class="nav-label">控制台</div>
        <nav class="library-nav">
          <RouterLink :to="{ path: '/console', query: { tab: 'overview' } }" :class="{ selected: $route.query.tab !== 'libraries' }"><span><FluentIcon name="dashboard" /> 系统概览</span><span v-if="catalog.health?.scan_errors.length" class="badge">{{ catalog.health.scan_errors.length }}</span></RouterLink>
          <RouterLink :to="{ path: '/console', query: { tab: 'libraries' } }" :class="{ selected: $route.query.tab === 'libraries' }"><span><FluentIcon name="folder" /> 游戏库管理</span></RouterLink>
        </nav>
      </template>
      <template v-else>
        <div class="nav-label">游戏库</div>
        <nav class="library-nav">
          <RouterLink to="/" :class="{ selected: $route.path === '/' && !$route.query.library }"><span><FluentIcon name="all" /> 全部游戏</span><span>{{ catalog.health?.game_count ?? '—' }}</span></RouterLink>
          <RouterLink v-for="lib in catalog.libraries" :key="lib.id" :to="{ path: '/', query: { library: lib.id } }" :class="{ selected: $route.path === '/' && $route.query.library === lib.id }"><span><FluentIcon name="library" /> {{ lib.name }} <i v-if="lib.error_count" class="dot"></i></span><span>{{ lib.game_count }}</span></RouterLink>
        </nav>
      </template>
      <div class="nav-bottom">
        <RouterLink v-if="$route.path !== '/console'" to="/console" class="nav-item"><span><FluentIcon name="settings" /> 控制台</span><span v-if="catalog.health?.scan_errors.length" class="badge">{{ catalog.health.scan_errors.length }}</span></RouterLink>
        <button class="nav-item" @click="dark = !dark; applyTheme()"><FluentIcon :name="dark ? 'sun' : 'moon'" /> {{ dark ? '切换浅色' : '切换深色' }}</button>
      </div>
    </aside>
    <main class="main">
      <div v-if="catalog.bootError" class="boot-error" role="alert">服务连接失败：{{ catalog.bootError }} <button @click="retry">重试</button></div>
      <slot />
    </main>
  </div>
</template>
