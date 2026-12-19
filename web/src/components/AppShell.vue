<script setup lang="ts">
import { ref, onMounted, onUnmounted } from 'vue'
import FluentIcon from './FluentIcon.vue'
import { catalog } from '../state/catalog'
const dark = ref(!window.matchMedia('(prefers-color-scheme: light)').matches)
function applyTheme() { document.documentElement.dataset.theme = dark.value ? 'dark' : 'light' }
applyTheme()
function focus() { delete document.documentElement.dataset.windowInactive }
function blur() { document.documentElement.dataset.windowInactive = '' }
onMounted(() => { window.addEventListener('focus', focus); window.addEventListener('blur', blur); if (!document.hasFocus()) blur() })
onUnmounted(() => { window.removeEventListener('focus', focus); window.removeEventListener('blur', blur); focus() })
</script>
<template><div class="shell"><aside class="sidebar"><div class="brand"><strong><FluentIcon name="brand" /> Arcadock</strong><small>自托管游戏库</small></div><div class="nav-label">游戏库</div><nav class="library-nav"><RouterLink :to="{path:'/'}" :class="{selected: $route.path === '/' && !$route.query.library}"><span><FluentIcon name="all" />  全部游戏</span><span>{{ catalog.health?.game_count ?? '—' }}</span></RouterLink><RouterLink v-for="lib in catalog.libraries" :key="lib.id" :to="{path:'/',query:{library:lib.id}}" :class="{selected:$route.path === '/' && $route.query.library === lib.id}"><span><FluentIcon name="library" />  {{ lib.name }} <i v-if="lib.error_count" class="dot"></i></span><span>{{ lib.game_count }}</span></RouterLink></nav><div class="nav-bottom"><RouterLink to="/ops" class="nav-item" :class="{selected: $route.path === '/ops'}"><span><FluentIcon name="settings" />  运维状态</span><span v-if="catalog.health?.scan_errors.length" class="badge">{{ catalog.health.scan_errors.length }}</span></RouterLink><button class="nav-item" @click="dark = !dark; applyTheme()"><FluentIcon :name="dark ? 'sun' : 'moon'" />  {{ dark ? '切换浅色' : '切换深色' }}</button></div></aside><main class="main"><slot /></main></div></template>