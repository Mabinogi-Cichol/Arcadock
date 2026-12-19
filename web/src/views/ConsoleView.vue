<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { useRoute } from 'vue-router'
import { api, type AdminLibrary } from '../api'
import { catalog, errorMessage, lockAdmin, refreshCatalog, verifyAdminToken } from '../state/catalog'
import { formatTime } from '../utils/format'
import AdminAuthBanner from '../components/AdminAuthBanner.vue'
import LibraryEditorDialog from '../components/LibraryEditorDialog.vue'
const route = useRoute(), tab = computed(() => route.query.tab === 'libraries' ? 'libraries' : 'overview')
const libraries = ref<AdminLibrary[]>([]), error = ref(''), result = ref(''), busy = ref(false), editor = ref(false), editing = ref<AdminLibrary | null>(null), deleting = ref<AdminLibrary | null>(null)
async function loadLibraries() {
  if (!catalog.adminVerified) return
  try { libraries.value = (await api.adminLibraries(catalog.adminToken)).libraries; error.value = '' } catch (e) { error.value = errorMessage(e) }
}
watch(() => catalog.adminVerified, verified => { if (verified) loadLibraries(); else libraries.value = [] })
onMounted(async () => {
  if (!catalog.adminVerified && catalog.adminToken && catalog.adminEnabled !== false) { try { await verifyAdminToken() } catch { lockAdmin() } }
  else if (catalog.adminVerified) await loadLibraries()
})
async function rescan() {
  if (!catalog.adminVerified) { error.value = '请先验证管理员令牌。'; return }
  busy.value = true; error.value = ''; result.value = ''
  try { const data = await api.rescan(catalog.adminToken); await refreshCatalog(); result.value = `扫描完成：耗时 ${data.duration_ms} ms · ETag ${data.etag} · ${data.scan_errors.length} 条异常` } catch (e) { error.value = errorMessage(e) } finally { busy.value = false }
}
async function changed() { editor.value = false; deleting.value = null; try { await refreshCatalog(); await loadLibraries() } catch (e) { error.value = errorMessage(e) } }
async function remove() { if (!deleting.value) return; busy.value = true; try { await api.deleteLibrary(deleting.value.id, catalog.adminToken); await changed() } catch (e) { error.value = errorMessage(e) } finally { busy.value = false } }
</script>
<template>
  <div class="page console-page">
    <header class="page-heading"><h1>{{ tab === 'overview' ? '系统概览' : '游戏库管理' }}</h1><button v-if="catalog.adminVerified" @click="lockAdmin">退出管理</button></header>
    <template v-if="tab === 'overview'">
      <template v-if="catalog.health">
        <div class="stats">
          <div class="surface stat"><span>服务状态</span><strong :class="{ warning: catalog.health.scan_errors.length }">{{ catalog.health.scan_errors.length ? '含异常' : '正常' }}</strong></div>
          <div class="surface stat"><span>游戏库数</span><strong>{{ catalog.health.library_count }}</strong></div>
          <div class="surface stat"><span>总游戏数</span><strong>{{ catalog.health.game_count }}</strong></div>
          <div class="surface stat"><span>扫描异常数</span><strong :class="{ error: catalog.health.scan_errors.length }">{{ catalog.health.scan_errors.length }}</strong></div>
        </div>
        <p class="muted scan-time">配置模式：{{ catalog.adminSession?.config_mode || '验证后查看' }} · 数据目录：{{ catalog.adminSession?.data_dir || '验证后查看' }} · 最近扫描：{{ formatTime(catalog.health.scanned_at) }}</p>
        <div class="ops-columns">
          <section class="surface panel"><h2>游戏库统计</h2><div class="table-wrap"><table><thead><tr><th>库名称</th><th>ID</th><th>源目录</th><th>游戏</th><th>异常</th></tr></thead><tbody><tr v-for="lib in catalog.libraries" :key="lib.id" tabindex="0" @click="$router.push({ path: '/', query: { library: lib.id } })" @keydown.enter="$router.push({ path: '/', query: { library: lib.id } })"><td>{{ lib.name }}</td><td>{{ lib.id }}</td><td>{{ lib.path_count }}</td><td>{{ lib.game_count }}</td><td :class="{ error: lib.error_count }">{{ lib.error_count }}</td></tr></tbody></table></div></section>
          <section class="surface panel"><h2>重新扫描游戏库</h2><p v-if="!catalog.adminVerified" class="muted">请先验证管理员令牌。</p><AdminAuthBanner v-if="!catalog.adminVerified" /><button class="primary" :disabled="busy" @click="rescan">立即重新扫描</button><p v-if="result" class="success">{{ result }}</p></section>
        </div>
        <section class="surface panel errors"><h2>扫描异常诊断 <span class="count">{{ catalog.health.scan_errors.length }}</span></h2><p v-if="!catalog.health.scan_errors.length" class="success">所有游戏库与元数据均扫描正常</p><div v-for="(item, i) in catalog.health.scan_errors" :key="i" class="error-row"><span class="badge">{{ item.item_id ? '元数据异常' : '目录源异常' }}</span> {{ item.library_id }} <span v-if="item.item_id">· {{ item.item_id }}</span><RouterLink v-if="item.item_id" class="text-button" :to="{ path: `/games/${item.item_id}`, query: { manage: '1' } }">前往修正 →</RouterLink><p>路径：{{ item.path }}</p><p>原因：{{ item.reason }}</p></div></section>
      </template>
      <p v-else class="muted">正在加载状态…</p>
    </template>
    <template v-else>
      <AdminAuthBanner v-if="!catalog.adminVerified" />
      <template v-else>
        <p v-if="catalog.adminSession?.config_mode === 'single_repo'" class="notice">当前以 --repo-dir 单目录模式运行，游戏库配置为只读；改用 arcadock.toml 启动后即可在此增删游戏库与目录</p>
        <div v-else class="actions end"><button class="primary" @click="editing = null; editor = true">+ 新建游戏库</button></div>
        <section v-for="lib in libraries" :key="lib.id" class="surface panel library-card"><div class="dialog-heading"><div><h2>{{ lib.name }}</h2><p class="muted">{{ lib.id }} · {{ lib.game_count }} 款游戏 · <span :class="{ error: lib.error_count }">{{ lib.error_count }} 异常</span></p></div><div class="actions"><button :disabled="!catalog.adminSession?.config_writable" @click="editing = lib; editor = true">编辑</button><button :disabled="!catalog.adminSession?.config_writable || libraries.length <= 1" :title="libraries.length <= 1 ? '至少保留一个游戏库' : ''" @click="deleting = lib">删除</button></div></div><p v-for="path in lib.paths" :key="path.raw" class="path-text"><span :class="path.exists && path.is_dir && path.readable ? 'success' : 'error'">● {{ path.exists && path.is_dir && path.readable ? '在线' : '离线' }}</span> {{ path.raw }}<br><span class="muted">{{ path.resolved }}</span></p></section>
      </template>
    </template>
    <p v-if="error" class="error" role="alert">{{ error }}</p>
    <LibraryEditorDialog v-if="editor" :library="editing" @close="editor = false" @saved="changed" />
    <div v-if="deleting" class="modal-overlay" @click.self="deleting = null"><section class="modal-surface" role="dialog" aria-modal="true" aria-label="删除游戏库"><h2>删除 {{ deleting.name }}？</h2><p>仅从配置中移除游戏库，不会删除硬盘上的游戏文件或元数据。</p><div class="actions end"><button @click="deleting = null">取消</button><button :disabled="busy" @click="remove">确认删除</button></div></section></div>
  </div>
</template>
