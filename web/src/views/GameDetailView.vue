<script setup lang="ts">
import { ref, watch } from 'vue'
import { useRoute } from 'vue-router'
import { api, type Detail } from '../api'
import { catalog, errorMessage } from '../state/catalog'
import { formatSize, formatNumber } from '../utils/format'
import FluentIcon from '../components/FluentIcon.vue'
import GameManageDrawer from '../components/GameManageDrawer.vue'
const route = useRoute(), game = ref<Detail | null>(null), loading = ref(true), error = ref(''), drawer = ref(false), hint = ref(false), logoFailed = ref(false), coverFailed = ref(false), iconFailed = ref(false), stamp = ref(Date.now())
async function load() { loading.value = true; error.value = ''; try { game.value = await api.game(String(route.params.id)) } catch(e) { error.value = errorMessage(e) } finally { loading.value = false } }
watch(() => route.params.id, load, { immediate:true })
watch(() => route.query.manage, value => { if (value === '1') drawer.value = true }, { immediate: true })
function updated(g: Detail) { game.value = g; stamp.value = Date.now(); logoFailed.value = false; coverFailed.value = false; iconFailed.value = false }
function image(url?: string) { return url ? `${url}?v=${stamp.value}` : undefined }
</script>
<template>
  <div class="detail-page">
    <RouterLink :to="{ path: '/', query: (typeof route.query.fromLibrary === 'string' && route.query.fromLibrary) || game?.library_id ? { library: (typeof route.query.fromLibrary === 'string' && route.query.fromLibrary) || game?.library_id } : {} }" class="back-link">
      <FluentIcon name="back" /> 返回游戏库</RouterLink>
    <div v-if="loading" class="empty">正在加载游戏…</div>
    <div v-else-if="error" class="empty">
      <h2>无法加载游戏</h2>
      <p>{{ error }}</p>
      <button @click="load">重试</button>
    </div>
    <template v-else-if="game">
      <div class="detail-hero" :style="game.assets.hero ? { backgroundImage: `linear-gradient(to top, var(--bg-mica) 0%, transparent 100%), linear-gradient(90deg, var(--bg-mica) 0%, transparent 100%), url('${image(game.assets.hero)}')` } : {}">
        <div class="detail-intro">
          <div class="detail-cover poster">
            <img v-if="game.assets.cover_p && !coverFailed" :src="image(game.assets.cover_p)" :alt="game.title" @error="coverFailed = true">
            <div v-else class="poster-placeholder">
              <span class="initial">{{ game.title.slice(0,1) }}</span>
              <strong>{{ game.title }}</strong>
            </div>
          </div>
          <div class="detail-copy">
            <img v-if="game.assets.logo && !logoFailed" class="game-logo" :src="image(game.assets.logo)" :alt="game.title" @error="logoFailed = true">
            <h1 v-else>{{ game.title }}</h1>
            <div class="metadata">
              <img v-if="game.assets.icon && !iconFailed" class="game-icon" :src="image(game.assets.icon)" alt="" @error="iconFailed = true">{{ catalog.libraries.find(l => l.id === game?.library_id)?.name || game.library_id }}<template v-if="game.version"> · {{ game.version }}</template> · {{ formatSize(game.size_bytes) }} · {{ formatNumber(game.file_count) }} 个文件 · 源目录名：{{ game.folder_name }}</div>
          <div class="detail-tags">
            <span v-for="t in game.steam.tags" :key="t" class="chip">{{ t }}</span>
          </div>
          <div class="actions">
            <a :href="game.download_url" download class="button primary">
              <FluentIcon name="download" /> 下载游戏 (ZIP)</a>
            <button class="button" @click="hint = !hint">
              <FluentIcon name="gamepad" /> 一键安装至 Steam</button>
            <button class="button" @click="drawer = true">
              <FluentIcon name="more" /> 管理</button>
          </div>
          <Transition name="fade-slide">
            <div v-if="hint" class="hint">一键安装将在 Phase 4 由本地客户端支持。 <button class="text-button" @click="drawer = true; hint = false">打开管理面板</button>
          </div>
        </Transition>
      </div>
    </div>
  </div>
  <section v-if="game.summary" class="about">
    <h2>关于此游戏</h2>
    <p v-if="game.summary" class="summary">{{ game.summary }}</p>
  </section>
  <GameManageDrawer v-if="drawer" :game="game" :stamp="stamp" @close="drawer = false" @updated="updated" />
</template>
</div>
</template>
