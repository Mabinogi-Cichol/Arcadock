<script setup lang="ts">
import { computed, onUnmounted, ref, watch } from 'vue'
import { useRoute } from 'vue-router'
import { api, type Game } from '../api'
import { catalog, errorMessage } from '../state/catalog'
import FluentIcon from '../components/FluentIcon.vue'
import GameCard from '../components/GameCard.vue'
const route = useRoute(), games = ref<Game[]>([]), hasLoaded = ref(false), fetching = ref(false), error = ref(''), search = ref(''), tag = ref('')
const library = computed(() => typeof route.query.library === 'string' ? route.query.library : '')
const missingLibrary = computed(() => !!library.value && catalog.revision > 0 && !catalog.libraries.some(l => l.id === library.value))
const title = computed(() => catalog.libraries.find(l => l.id === library.value)?.name || '全部游戏')
let requestId = 0
let fetchTimer: number | undefined
function clearFetchTimer() { if (fetchTimer !== undefined) { window.clearTimeout(fetchTimer); fetchTimer = undefined } }
async function load() {
  const current = ++requestId
  clearFetchTimer()
  error.value = ''
  if (hasLoaded.value) {
    fetchTimer = window.setTimeout(() => { if (current === requestId) fetching.value = true }, 180)
  }
  try {
    const data = await api.games(library.value)
    if (current === requestId) games.value = data.games
  } catch (e) {
    if (current === requestId) error.value = errorMessage(e)
  } finally {
    if (current === requestId) { clearFetchTimer(); fetching.value = false; hasLoaded.value = true }
  }
}
onUnmounted(clearFetchTimer)
watch([library, () => catalog.revision], () => { tag.value = ''; load() }, { immediate: true })
const tags = computed(() => { const counts = new Map<string, number>(); games.value.forEach(g => new Set(g.tags).forEach(t => counts.set(t, (counts.get(t) || 0) + 1))); return [...counts.keys()].sort((a,b) => counts.get(b)! - counts.get(a)! || a.localeCompare(b)) })
const filtered = computed(() => { const q = search.value.trim().toLocaleLowerCase(); return games.value.filter(g => (!tag.value || g.tags.includes(tag.value)) && (!q || [g.title,g.folder_name,...g.tags].some(x => x.toLocaleLowerCase().includes(q)))) })
function clear() { search.value = ''; tag.value = '' }
</script>
<template>
  <div class="page">
    <header class="page-heading">
      <div>
        <h1>{{ title }} <span class="count">{{ search || tag ? `${filtered.length} / ${games.length}` : games.length }}</span>
      </h1>
    </div>
    <div class="search">
      <FluentIcon name="search" />
      <input v-model="search" aria-label="搜索游戏" placeholder="搜索标题、文件夹或标签">
      <Transition name="fade-scale">
        <button v-if="search" class="icon-button" aria-label="清空搜索" @click="search = ''">
          <FluentIcon name="close" />
        </button>
      </Transition>
    </div>
  </header>
  <div class="filters">
    <span class="muted">标签</span>
    <button class="chip" :class="{active: !tag}" @click="tag = ''">全部</button>
    <button v-for="t in tags" :key="t" class="chip" :class="{active:tag === t}" @click="tag = tag === t ? '' : t">{{ t }}</button>
    <Transition name="fade-scale">
      <button v-if="tag || search" class="text-button" @click="clear">清空筛选</button>
    </Transition>
  </div>
  <div v-if="missingLibrary" class="empty">
    <h2>该游戏库不存在或已移除</h2>
    <RouterLink to="/" class="button">查看全部游戏</RouterLink>
  </div>
  <div v-else-if="!hasLoaded" class="game-grid">
    <div v-for="i in 8" :key="i" class="skeleton">
    </div>
  </div>
  <div v-else-if="error" class="empty">
    <h2>无法加载游戏</h2>
    <p>{{ error }}</p>
    <button @click="load">重试</button>
  </div>
  <div v-else-if="!games.length" class="empty">
    <div class="empty-icon">
      <FluentIcon name="all" />
    </div>
    <h2>这里还没有游戏</h2>
    <p>游戏库为空，或尚未完成扫描。</p>
  </div>
  <div v-else-if="!filtered.length" class="empty">
    <h2>没有找到匹配的游戏</h2>
    <p>尝试其他关键词或标签。</p>
    <button @click="clear">清空筛选</button>
  </div>
  <div v-else class="game-grid" :class="{ 'is-fetching': fetching }">
    <GameCard v-for="game in filtered" :key="game.id" :game="game" :library-name="!library ? catalog.libraries.find(l => l.id === game.library_id)?.name : undefined" />
    </div>
  </div>
</template>
