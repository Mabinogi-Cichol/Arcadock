<script setup lang="ts">
import { ref } from 'vue'
import { catalog } from '../state/catalog'
const dark = ref(!window.matchMedia('(prefers-color-scheme: light)').matches)
function applyTheme() { document.documentElement.dataset.theme = dark.value ? 'dark' : 'light' }
applyTheme()
</script>
<template><div class="shell"><aside class="sidebar"><div class="brand"><strong>◈ &nbsp;Arcadock</strong><small>自托管游戏库</small></div><div class="nav-label">游戏库</div><nav class="library-nav"><RouterLink :to="{path:'/'}" :class="{selected: $route.path === '/' && !$route.query.library}"><span>▦ &nbsp; 全部游戏</span><span>{{ catalog.health?.game_count ?? '—' }}</span></RouterLink><RouterLink v-for="lib in catalog.libraries" :key="lib.id" :to="{path:'/',query:{library:lib.id}}" :class="{selected:$route.path === '/' && $route.query.library === lib.id}"><span>▣ &nbsp; {{ lib.name }} <i v-if="lib.error_count" class="dot"></i></span><span>{{ lib.game_count }}</span></RouterLink></nav><div class="nav-bottom"><RouterLink to="/ops" class="nav-item"><span>⚙ &nbsp; 运维状态</span><span v-if="catalog.health?.scan_errors.length" class="badge">{{ catalog.health.scan_errors.length }}</span></RouterLink><button class="nav-item" @click="dark = !dark; applyTheme()">◐ &nbsp; {{ dark ? '切换浅色' : '切换深色' }}</button></div></aside><main class="main"><slot /></main></div></template>