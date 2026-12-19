<script setup lang="ts">
import { nextTick, onMounted, ref, watch } from 'vue'
import { useRoute } from 'vue-router'
import type { Game } from '../api'
import { formatSize } from '../utils/format'
const route = useRoute()
const props = defineProps<{game: Game; libraryName?: string}>()
const imgRef = ref<HTMLImageElement | null>(null)
const failed = ref(false), loaded = ref(false)
function syncLoaded() {
  if (imgRef.value?.complete && imgRef.value.naturalWidth > 0) loaded.value = true
}
onMounted(syncLoaded)
watch(() => props.game.assets.cover_p, (next, prev) => {
  if (next === prev) return
  failed.value = false
  loaded.value = false
  nextTick(syncLoaded)
})
</script>
<template>
  <RouterLink class="game-card" :to="{ path: `/games/${game.id}`, query: typeof route.query.library === 'string' && route.query.library ? { fromLibrary: route.query.library } : {} }">
    <div class="poster">
      <img ref="imgRef" v-if="game.assets.cover_p && !failed" :src="game.assets.cover_p" :alt="game.title" loading="lazy" :class="{ loaded }" @load="loaded = true" @error="failed = true">
      <div v-else class="poster-placeholder">
        <span class="initial">{{ (game.title || game.folder_name).slice(0,1) }}</span>
        <strong>{{ game.title || game.folder_name }}</strong>
        <small v-if="!game.has_metadata">未补齐元数据</small>
      </div>
    </div>
    <div class="card-info">
      <strong class="card-title">{{ game.title }}</strong>
      <span class="muted">{{ game.version ? game.version + ' · ' : '' }}{{ formatSize(game.size_bytes) }}</span>
      <span v-if="libraryName" class="chip library-badge">{{ libraryName }}</span>
    </div>
  </RouterLink>
</template>
