<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import {
  api, type AdminLibrary, type AdminLibraryPath, type AdminUser, type PluginInfo, type PluginNetworkSettings,
  type PluginReport, type PluginSettingValue, type PluginTestResult, type ScrapeItemStatus,
  type ScrapeJob, type ScrapeJobDetail,
} from '../api'
import { auth } from '../state/auth'
import { catalog, errorMessage, refreshCatalog, toast } from '../state/catalog'
import { formatSize, formatTime } from '../utils/format'
import LibraryCover from '../components/LibraryCover.vue'
import LibraryScrapeDialog from '../components/LibraryScrapeDialog.vue'
import LibraryEditorDialog from '../components/LibraryEditorDialog.vue'
import LibraryImageDialog from '../components/LibraryImageDialog.vue'
import UserEditorDialog from '../components/UserEditorDialog.vue'
import ResetPasswordDialog from '../components/ResetPasswordDialog.vue'
import FluentIcon from '../components/FluentIcon.vue'

const route = useRoute()
const router = useRouter()

const tab = computed<'overview' | 'libraries' | 'users' | 'plugins'>(() => {
  if (route.query.tab === 'libraries') return 'libraries'
  if (route.query.tab === 'users') return 'users'
  if (route.query.tab === 'plugins') return 'plugins'
  return 'overview'
})

const libraries = ref<AdminLibrary[]>([])
const users = ref<AdminUser[]>([])
const usersLoaded = ref(false)
const scrapingLibrary = ref<AdminLibrary | null>(null)
const pluginReport = ref<PluginReport | null>(null)
const pluginError = ref('')
const pluginLoading = ref(false)
const network = ref<PluginNetworkSettings | null>(null)
const proxyInput = ref('')
const clearProxy = ref(false)
const timeout = ref<number | string>(15)
const networkBusy = ref(false)
const networkError = ref('')
const pluginSources = { builtin: '内置', external: '外置' }
const pluginCapabilities = { metadata: '元数据', artwork: '艺术图' }

interface PluginDraft {
  values: Record<string, PluginSettingValue>
  clear: string[]
  busy: boolean
  error: string
  test: PluginTestResult | null
}

const pluginDrafts = ref<Record<string, PluginDraft>>({})

function setPluginReport(report: PluginReport) {
  pluginReport.value = report
  pluginDrafts.value = Object.fromEntries(report.plugins.map(plugin => [
    plugin.manifest.id, {
      values: Object.fromEntries(plugin.manifest.settings.map(field => {
        const value = plugin.settings.values[field.key]
        if (field.type === 'secret') return [field.key, '']
        return [field.key, typeof value === 'object' ? '' : value ?? (field.type === 'boolean' ? false : '')]
      })),
      clear: [], busy: false, error: '', test: null,
    },
  ]))
}

function setNetwork(settings: PluginNetworkSettings) {
  network.value = settings
  proxyInput.value = ''
  clearProxy.value = false
  timeout.value = settings.request_timeout_secs
}

async function loadPlugins(reload = false) {
  if (pluginLoading.value || Object.values(pluginDrafts.value).some(draft => draft.busy)) return
  pluginLoading.value = true
  pluginError.value = ''
  try {
    if (reload) {
      setPluginReport(await api.reloadPlugins())
      toast('插件已重新加载')
    } else {
      const data = await api.getPlugins()
      setPluginReport(data)
      setNetwork(data.network)
    }
  } catch {
    pluginError.value = reload ? '重新加载插件失败，请重试。' : '无法读取插件配置，请重试。'
  } finally {
    pluginLoading.value = false
  }
}

async function saveNetwork() {
  if (!network.value || networkBusy.value) return
  networkError.value = ''
  const proxy = clearProxy.value ? '' : proxyInput.value.trim()
  const seconds = Number(timeout.value)
  if (!Number.isInteger(seconds) || seconds < 3 || seconds > 60) {
    networkError.value = '请求超时必须为 3～60 秒之间的整数。'
    return
  }
  if (!clearProxy.value && network.value.proxy_url && !proxy) {
    networkError.value = '请输入完整代理地址，或勾选清空代理。'
    return
  }
  if (proxy) {
    const url = URL.canParse(proxy) ? new URL(proxy) : null
    if (!url?.hostname || !/^(https?|socks5h?):$/.test(url.protocol)) {
      networkError.value = '请输入有效的 HTTP、HTTPS 或 SOCKS5 代理地址。'
      return
    }
  }
  networkBusy.value = true
  try {
    const data = await api.updatePluginSettings({ proxy_url: proxy, request_timeout_secs: seconds })
    setNetwork(data.network)
    toast('网络配置已保存')
  } catch {
    networkError.value = '无法保存网络配置，请检查代理地址和超时设置。'
  } finally {
    networkBusy.value = false
  }
}

function secretConfigured(plugin: PluginInfo, key: string) {
  const value = plugin.settings.values[key]
  return typeof value === 'object' && value.has_value
}

async function savePlugin(plugin: PluginInfo, enabled?: boolean) {
  const id = plugin.manifest.id
  const draft = pluginDrafts.value[id]
  if (draft.busy || pluginLoading.value) return
  draft.busy = true
  draft.error = ''
  const values = Object.fromEntries(plugin.manifest.settings.flatMap(field => {
    const value = draft.values[field.key]
    if (field.type !== 'secret') {
      const current = plugin.settings.values[field.key]
      return value === current || (current === undefined && (value === '' || value === false))
        ? [] : [[field.key, value]]
    }
    if (draft.clear.includes(field.key)) return [[field.key, '']]
    return value === '' ? [] : [[field.key, value]]
  }))
  try {
    const data = await api.updatePlugin(id, enabled === undefined ? { values } : { enabled })
    plugin.settings = data.settings
    if (enabled === undefined) {
      for (const field of plugin.manifest.settings) {
        if (field.type === 'secret') draft.values[field.key] = ''
      }
      draft.clear = []
    }
    draft.test = null
    toast(enabled === undefined ? '插件配置已保存' : enabled ? '插件已启用' : '插件已停用')
  } catch {
    draft.error = '无法保存插件配置，请检查参数后重试。'
  } finally {
    draft.busy = false
  }
}

function togglePlugin(plugin: PluginInfo, event: Event) {
  const control = event.target as HTMLInputElement
  control.checked = plugin.settings.enabled
  void savePlugin(plugin, !plugin.settings.enabled)
}

async function testPlugin(plugin: PluginInfo) {
  const id = plugin.manifest.id
  const draft = pluginDrafts.value[id]
  if (draft.busy || pluginLoading.value) return
  draft.busy = true
  draft.error = ''
  draft.test = null
  try {
    draft.test = await api.testPlugin(id)
  } catch {
    draft.error = '无法执行连接测试，请重试。'
  } finally {
    draft.busy = false
  }
}

const jobStatuses = { queued: '排队中', running: '运行中', completed: '已完成', cancelled: '已取消', failed: '失败' }
const itemStatuses = { succeeded: '成功', skipped: '跳过', unmatched: '未匹配', failed: '失败' }
const jobs = ref<ScrapeJob[]>([])
const jobDetails = ref<Record<string, ScrapeJobDetail>>({})
const cancelling = ref<string[]>([])
const jobsLoading = ref(false)
const jobsLoaded = ref(false)
const jobsError = ref('')
let jobTimer: number | undefined
let disposed = false

function isActiveJob(job: ScrapeJob) {
  return job.status === 'queued' || job.status === 'running'
}

const jobRows = computed(() => jobs.value.map(job => {
  const detail = jobDetails.value[job.id]
  const counts: Record<ScrapeItemStatus, number> = { succeeded: 0, skipped: 0, unmatched: 0, failed: 0 }
  for (const item of detail?.items ?? []) counts[item.status]++
  return { job, detail, counts }
}).sort((a, b) => Number(isActiveJob(b.job)) - Number(isActiveJob(a.job))))

async function loadJobs() {
  if (disposed || tab.value !== 'plugins' || jobsLoading.value) return
  window.clearTimeout(jobTimer)
  jobsLoading.value = true
  jobsError.value = ''
  try {
    const data = await api.listScrapeJobs()
    const previous = jobs.value
    const details = await Promise.allSettled(data.jobs.map(async job => {
      const known = jobDetails.value[job.id]
      if (known && known.status === job.status && known.processed === job.processed) return known
      return (await api.getScrapeJob(job.id)).job
    }))
    if (disposed || tab.value !== 'plugins') return
    const snapshots = details.flatMap(result => result.status === 'fulfilled' ? [result.value] : [])
    const byId = Object.fromEntries(snapshots.map(job => [job.id, job]))
    jobs.value = data.jobs.map(job => byId[job.id] ?? job)
    jobDetails.value = byId
    cancelling.value = cancelling.value.filter(id => jobs.value.some(job => job.id === id && isActiveJob(job)))
    jobsLoaded.value = true
    if (details.some(result => result.status === 'rejected')) jobsError.value = '部分任务详情暂不可用。'
    if (jobs.value.some(job => !isActiveJob(job) && previous.some(old => old.id === job.id && isActiveJob(old)))) {
      void refreshCatalog().catch(() => toast('刮削任务已结束，游戏库摘要刷新失败。'))
    }
  } catch {
    jobsError.value = '无法读取刮削任务，请重试。'
  } finally {
    jobsLoading.value = false
    if (!disposed && tab.value === 'plugins' && jobs.value.some(isActiveJob)) {
      jobTimer = window.setTimeout(loadJobs, 2000)
    }
  }
}

async function cancelJob(job: ScrapeJob) {
  if (cancelling.value.includes(job.id)) return
  cancelling.value.push(job.id)
  try {
    await api.cancelScrapeJob(job.id)
    toast('已请求取消刮削任务')
    void loadJobs()
  } catch {
    cancelling.value = cancelling.value.filter(id => id !== job.id)
    toast('无法取消刮削任务，请重试。')
  }
}

const error = ref('')
const result = ref('')
const busy = ref(false)

const editor = ref(false)
const editing = ref<AdminLibrary | null>(null)
const deleting = ref<AdminLibrary | null>(null)
const imageEditing = ref<AdminLibrary | null>(null)
const openMenuId = ref<string | null>(null)
const expandedPaths = ref<Set<string>>(new Set())
const scanningIds = ref<Set<string>>(new Set())

const userEditor = ref(false)
const editingUser = ref<AdminUser | null>(null)
const resettingUser = ref<AdminUser | null>(null)
const deletingUser = ref<AdminUser | null>(null)

const pageTitle = computed(() => {
  if (tab.value === 'libraries') return '游戏库管理'
  if (tab.value === 'users') return '用户管理'
  if (tab.value === 'plugins') return '刮削插件'
  return '系统概览'
})

const canWriteConfig = computed(() => Boolean(catalog.overview?.config_writable))

const enabledAdminCount = computed(
  () => users.value.filter(u => u.role === 'admin' && !u.disabled).length
)

const userStats = computed(() => {
  const adminCount = users.value.filter(u => u.role === 'admin').length
  const memberCount = users.value.length - adminCount
  return { total: users.value.length, adminCount, memberCount }
})

function isSelf(user: AdminUser) {
  return auth.user?.id === user.id
}

function isLastEnabledAdmin(user: AdminUser) {
  return user.role === 'admin' && !user.disabled && enabledAdminCount.value <= 1
}

function libraryAccessText(user: AdminUser) {
  if (user.role === 'admin' || user.library_access.mode === 'all') {
    return '全部游戏库'
  }
  const ids = user.library_access.library_ids
  if (!ids.length) return '未分配游戏库'
  return ids
    .map(id => {
      const found = catalog.libraries.find(lib => lib.id === id)
      return found ? found.name : `${id}（已移除）`
    })
    .join('、')
}

function disableReason(user: AdminUser): string {
  if (isSelf(user)) return '不能禁用当前登录的管理员账号'
  if (isLastEnabledAdmin(user)) return '至少需要保留一个启用的超级管理员'
  return ''
}

function deleteReason(user: AdminUser): string {
  if (isSelf(user)) return '不能删除当前登录的管理员账号'
  if (isLastEnabledAdmin(user)) return '至少需要保留一个启用的超级管理员'
  return ''
}

function isPathOnline(path: AdminLibraryPath) {
  return path.exists && path.is_dir && path.readable
}

function onlinePathCount(lib: AdminLibrary) {
  return lib.paths.filter(isPathOnline).length
}

function offlinePathCount(lib: AdminLibrary) {
  return lib.paths.length - onlinePathCount(lib)
}

function healthStatus(lib: AdminLibrary): { label: string; kind: 'ok' | 'warn' } {
  const offline = offlinePathCount(lib)
  if (offline > 0) {
    return { label: `${offline} 离线`, kind: 'warn' }
  }
  if (lib.error_count > 0) {
    return { label: `${lib.error_count} 异常`, kind: 'warn' }
  }
  return { label: '在线', kind: 'ok' }
}

function isScanning(id: string) {
  if (scanningIds.value.has(id)) return true
  return Boolean(libraries.value.find(lib => lib.id === id)?.scanning)
}

function togglePaths(id: string) {
  const next = new Set(expandedPaths.value)
  if (next.has(id)) {
    next.delete(id)
  } else {
    next.add(id)
  }
  expandedPaths.value = next
}

function toggleCardMenu(id: string) {
  openMenuId.value = openMenuId.value === id ? null : id
}

function closeCardMenu() {
  openMenuId.value = null
}

function onDocumentPointerDown(event: PointerEvent) {
  if (!openMenuId.value) return
  const target = event.target as HTMLElement | null
  if (target?.closest('.card-menu-anchor')) return
  closeCardMenu()
}

function onDocumentKeyDown(event: KeyboardEvent) {
  if (event.key === 'Escape' && openMenuId.value) {
    closeCardMenu()
  }
}

async function loadLibraries() {
  try {
    libraries.value = (await api.adminLibraries()).libraries
    error.value = ''
  } catch (e) {
    error.value = errorMessage(e)
  }
}

async function loadUsers() {
  try {
    users.value = (await api.adminUsers()).users
    usersLoaded.value = true
    error.value = ''
  } catch (e) {
    error.value = errorMessage(e)
  }
}

watch(
  tab,
  current => {
    error.value = ''
    closeCardMenu()
    if (current === 'libraries') loadLibraries()
    if (current === 'users') loadUsers()
    window.clearTimeout(jobTimer)
    if (current === 'plugins') {
      if (!pluginReport.value) void loadPlugins()
      void loadJobs()
    }
  },
  { immediate: true }
)

watch(
  () => catalog.revision,
  () => {
    if (tab.value === 'libraries') {
      loadLibraries()
    }
  }
)

onMounted(async () => {
  document.addEventListener('pointerdown', onDocumentPointerDown)
  document.addEventListener('keydown', onDocumentKeyDown)
  if (!catalog.overview) {
    try {
      await refreshCatalog()
    } catch (e) {
      error.value = errorMessage(e)
    }
  }
})

onUnmounted(() => {
  disposed = true
  window.clearTimeout(jobTimer)
  document.removeEventListener('pointerdown', onDocumentPointerDown)
  document.removeEventListener('keydown', onDocumentKeyDown)
})

async function rescan() {
  busy.value = true
  error.value = ''
  result.value = ''
  try {
    const data = await api.rescan()
    await refreshCatalog()
    if (tab.value === 'libraries') await loadLibraries()
    result.value = `扫描完成：耗时 ${data.duration_ms} ms · ETag ${data.etag} · ${data.scan_errors.length} 条异常`
  } catch (e) {
    error.value = errorMessage(e)
  } finally {
    busy.value = false
  }
}

async function rescanSingleLibrary(lib: AdminLibrary) {
  closeCardMenu()
  if (scanningIds.value.has(lib.id)) return
  const next = new Set(scanningIds.value)
  next.add(lib.id)
  scanningIds.value = next
  error.value = ''
  try {
    const data = await api.rescanLibrary(lib.id)
    await Promise.all([refreshCatalog(), loadLibraries()])
    toast(
      `「${lib.name}」扫描完成：耗时 ${data.duration_ms} ms · ${data.scan_errors.length} 条异常`
    )
  } catch (e) {
    error.value = errorMessage(e)
    toast(`「${lib.name}」扫描失败：${errorMessage(e)}`)
  } finally {
    const done = new Set(scanningIds.value)
    done.delete(lib.id)
    scanningIds.value = done
  }
}

function openCreateLibrary() {
  closeCardMenu()
  editing.value = null
  editor.value = true
}

function openEditLibrary(lib: AdminLibrary) {
  closeCardMenu()
  editing.value = lib
  editor.value = true
}

function openImageDialog(lib: AdminLibrary) {
  closeCardMenu()
  imageEditing.value = lib
}

function openImageFromEditor() {
  if (!editing.value) return
  const current = editing.value
  editor.value = false
  imageEditing.value = current
}

function openDeleteLibrary(lib: AdminLibrary) {
  closeCardMenu()
  deleting.value = lib
}

function browseLibrary(lib: AdminLibrary) {
  closeCardMenu()
  router.push(`/libraries/${encodeURIComponent(lib.id)}`)
}

async function coverUpdated(coverUrl: string | null) {
  const targetId = imageEditing.value?.id
  if (targetId && imageEditing.value) {
    imageEditing.value = { ...imageEditing.value, cover_url: coverUrl }
  }
  toast(coverUrl ? '游戏库封面已更新' : '已恢复自动拼贴封面')
  try {
    await Promise.all([refreshCatalog(), loadLibraries()])
  } catch (e) {
    error.value = errorMessage(e)
  }
}

async function changed() {
  editor.value = false
  deleting.value = null
  try {
    await refreshCatalog()
    await loadLibraries()
    if (catalog.libraries.some(lib => lib.scanning)) {
      toast('已保存，后台正在扫描游戏库…')
    }
  } catch (e) {
    error.value = errorMessage(e)
  }
}

async function removeLibrary() {
  if (!deleting.value) return
  busy.value = true
  try {
    await api.deleteLibrary(deleting.value.id)
    await changed()
  } catch (e) {
    error.value = errorMessage(e)
  } finally {
    busy.value = false
  }
}

async function userSaved() {
  userEditor.value = false
  editingUser.value = null
  await loadUsers()
}

async function passwordResetDone() {
  resettingUser.value = null
  await loadUsers()
}

async function toggleUserDisabled(user: AdminUser) {
  if (!user.disabled && (isSelf(user) || isLastEnabledAdmin(user))) return
  busy.value = true
  error.value = ''
  try {
    await api.updateUser(user.id, {
      display_name: user.display_name || undefined,
      role: user.role,
      disabled: !user.disabled,
      library_access: user.library_access,
    })
    toast(user.disabled ? `已启用 ${user.display_name || user.username}` : `已禁用 ${user.display_name || user.username}`)
    await loadUsers()
  } catch (e) {
    error.value = errorMessage(e)
  } finally {
    busy.value = false
  }
}

async function removeUser() {
  if (!deletingUser.value) return
  busy.value = true
  error.value = ''
  try {
    const targetName = deletingUser.value.display_name || deletingUser.value.username
    await api.deleteUser(deletingUser.value.id)
    deletingUser.value = null
    toast(`已删除用户 ${targetName}`)
    await loadUsers()
  } catch (e) {
    error.value = errorMessage(e)
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <div class="page console-page">
    <header class="page-heading console-heading">
      <h1>{{ pageTitle }}</h1>
      <div class="console-heading-actions">
        <RouterLink v-if="tab !== 'plugins'" class="button" :to="{ path: '/console', query: { tab: 'plugins' } }">
          <FluentIcon name="wand" /> 刮削插件
        </RouterLink>
        <button v-else type="button"
          :disabled="!pluginReport || pluginLoading || Object.values(pluginDrafts).some(draft => draft.busy)"
          @click="loadPlugins(true)">
          <FluentIcon name="refresh" :class="{ spinning: pluginLoading }" />
          {{ pluginLoading ? '正在加载…' : '重新加载插件' }}
        </button>
        <button
          v-if="tab === 'libraries' && canWriteConfig"
          class="primary"
          @click="openCreateLibrary"
        >
          <FluentIcon name="plus" /> 新建游戏库
        </button>
        <button
          v-if="tab === 'users'"
          class="primary"
          @click="editingUser = null; userEditor = true"
        >
          <FluentIcon name="plus" /> 新建用户
        </button>
      </div>
    </header>

    <template v-if="tab === 'overview'">
      <template v-if="catalog.overview">
        <div v-if="catalog.overview.legacy_token_configured" class="notice legacy-token-notice">
          <FluentIcon name="alert" />
          <span>
            检测到已配置旧版 <code>ARCADOCK_ADMIN_TOKEN</code>，该选项已弃用，仅临时保留供无头脚本调用；Web 端现已切换为本地管理员账户登录。
          </span>
        </div>

        <div class="stats">
          <div class="surface stat">
            <span>服务状态</span>
            <strong :class="{ warning: catalog.overview.scan_errors.length }">
              {{ catalog.overview.scan_errors.length ? '含异常' : '正常' }}
            </strong>
          </div>
          <div class="surface stat">
            <span>游戏库数</span>
            <strong>{{ catalog.overview.library_count }}</strong>
          </div>
          <div class="surface stat">
            <span>总游戏数</span>
            <strong>{{ catalog.overview.game_count }}</strong>
          </div>
          <div class="surface stat">
            <span>扫描异常数</span>
            <strong :class="{ error: catalog.overview.scan_errors.length }">
              {{ catalog.overview.scan_errors.length }}
            </strong>
          </div>
        </div>

        <p class="muted scan-time">
          配置模式：{{ catalog.overview.config_mode === 'file' ? '配置文件 (arcadock.toml)' : '单目录只读 (--repo-dir)' }}
          · 数据目录：{{ catalog.overview.data_dir }}
          · 最近扫描：{{ formatTime(catalog.overview.scanned_at) }}
        </p>

        <div class="ops-columns">
          <section class="surface panel">
            <h2>游戏库统计</h2>
            <div class="table-wrap">
              <table>
                <thead>
                  <tr>
                    <th>库名称</th>
                    <th>ID</th>
                    <th>源目录</th>
                    <th>游戏</th>
                    <th>异常</th>
                  </tr>
                </thead>
                <tbody>
                  <tr
                    v-for="lib in catalog.libraries"
                    :key="lib.id"
                    tabindex="0"
                    @click="$router.push(`/libraries/${encodeURIComponent(lib.id)}`)"
                    @keydown.enter="$router.push(`/libraries/${encodeURIComponent(lib.id)}`)"
                  >
                    <td>{{ lib.name }}</td>
                    <td>{{ lib.id }}</td>
                    <td>{{ lib.path_count }}</td>
                    <td>{{ lib.game_count }}</td>
                    <td :class="{ error: lib.error_count }">{{ lib.error_count }}</td>
                  </tr>
                </tbody>
              </table>
            </div>
          </section>

          <section class="surface panel">
            <h2>重新扫描游戏库</h2>
            <p class="muted small">
              重新读取配置并只读扫描所有源目录，扫描完成后原子更新内存索引。
            </p>
            <button class="primary" :disabled="busy" @click="rescan">
              <FluentIcon name="refresh" /> {{ busy ? '正在扫描…' : '立即重新扫描' }}
            </button>
            <p v-if="result" class="success scan-result">{{ result }}</p>
          </section>
        </div>

        <section class="surface panel errors">
          <h2>
            扫描异常诊断
            <span class="count">{{ catalog.overview.scan_errors.length }}</span>
          </h2>
          <p v-if="!catalog.overview.scan_errors.length" class="success">
            所有游戏库与元数据均扫描正常
          </p>
          <div
            v-for="(item, i) in catalog.overview.scan_errors"
            :key="i"
            class="error-row"
          >
            <span class="badge">{{ item.item_id ? '元数据异常' : '目录源异常' }}</span>
            {{ item.library_id }}
            <span v-if="item.item_id">· {{ item.item_id }}</span>
            <RouterLink
              v-if="item.item_id"
              class="text-button"
              :to="{ path: `/games/${item.item_id}`, query: { manage: '1' } }"
            >
              前往修正 →
            </RouterLink>
            <p>路径：{{ item.path }}</p>
            <p>原因：{{ item.reason }}</p>
          </div>
        </section>
      </template>
      <p v-else class="muted">正在加载系统概览…</p>
    </template>

    <template v-else-if="tab === 'libraries'">
      <div v-if="catalog.overview?.config_mode === 'single_repo'" class="notice">
        当前以 --repo-dir 单目录模式运行，游戏库配置为只读；仍可在此触发单库扫描与修改封面图。改用 arcadock.toml 启动后即可增删游戏库与目录。
      </div>

      <div class="library-card-grid">
        <article
          v-for="lib in libraries"
          :key="lib.id"
          class="surface library-manage-card"
          :class="{ 'is-menu-open': openMenuId === lib.id }"
        >
          <div class="library-card-media" @click="browseLibrary(lib)">
            <LibraryCover
              :library-id="lib.id"
              :name="lib.name"
              :cover-url="lib.cover_url"
              :preview-covers="lib.preview_covers"
              :loading="isScanning(lib.id)"
            />

            <span
              class="health-pill"
              :class="healthStatus(lib).kind === 'warn' ? 'is-warn' : 'is-ok'"
            >
              <span class="status-dot" :class="healthStatus(lib).kind === 'warn' ? 'is-offline' : 'is-online'"></span>
              {{ healthStatus(lib).label }}
            </span>

            <div class="card-menu-anchor" @click.stop>
              <button
                type="button"
                class="card-menu-trigger"
                aria-haspopup="menu"
                :aria-expanded="openMenuId === lib.id"
                :aria-label="`${lib.name} 更多操作`"
                @click.stop="toggleCardMenu(lib.id)"
              >
                <FluentIcon name="more" />
              </button>

              <Transition name="fade-scale">
                <div
                  v-if="openMenuId === lib.id"
                  class="card-dropdown modal-surface"
                  role="menu"
                  @click.stop
                >
                  <button
                    type="button"
                    class="dropdown-item"
                    role="menuitem"
                    :disabled="isScanning(lib.id)"
                    @click="rescanSingleLibrary(lib)"
                  >
                    <span class="dropdown-item-label">
                      <FluentIcon name="refresh" :class="{ spinning: isScanning(lib.id) }" />
                      <span>扫描此游戏库</span>
                    </span>
                  </button>

                  <button
                    type="button"
                    class="dropdown-item"
                    role="menuitem"
                    :disabled="!canWriteConfig"
                    @click="openEditLibrary(lib)"
                  >
                    <span class="dropdown-item-label">
                      <FluentIcon name="edit" />
                      <span>管理设置与目录</span>
                    </span>
                  </button>

                  <button
                    type="button"
                    class="dropdown-item"
                    role="menuitem"
                    @click="openImageDialog(lib)"
                  >
                    <span class="dropdown-item-label">
                      <FluentIcon name="image" />
                      <span>修改封面图</span>
                    </span>
                  </button>

                  <button
                    type="button"
                    class="dropdown-item"
                    role="menuitem"
                    @click="browseLibrary(lib)"
                  >
                    <span class="dropdown-item-label">
                      <FluentIcon name="external" />
                      <span>前往浏览</span>
                    </span>
                  </button>

                  <template v-if="canWriteConfig && libraries.length > 1">
                    <div class="dropdown-divider"></div>
                    <button
                      type="button"
                      class="dropdown-item dropdown-item-danger"
                      role="menuitem"
                      @click="openDeleteLibrary(lib)"
                    >
                      <span class="dropdown-item-label">
                        <FluentIcon name="trash" />
                        <span>删除游戏库</span>
                      </span>
                    </button>
                  </template>
                </div>
              </Transition>
            </div>
          </div>

          <div class="library-card-body">
            <div class="library-card-head">
              <h2 class="library-card-title" :title="lib.name">{{ lib.name }}</h2>
              <button
                type="button"
                class="text-button paths-toggle-btn"
                :aria-expanded="expandedPaths.has(lib.id)"
                @click="togglePaths(lib.id)"
              >
                <FluentIcon :name="expandedPaths.has(lib.id) ? 'chevron-down' : 'chevron-right'" />
                <span>路径</span>
              </button>
            </div>

            <p class="library-card-meta muted small">
              <span>{{ lib.id }}</span>
              <span>·</span>
              <span>{{ lib.game_count }} 款</span>
              <span>·</span>
              <span>{{ formatSize(lib.total_size_bytes) }}</span>
              <span>·</span>
              <span :class="{ error: offlinePathCount(lib) > 0 }">
                {{ onlinePathCount(lib) }}/{{ lib.paths.length }} 在线
              </span>
            </p>

            <div class="actions">
              <button type="button" @click="scrapingLibrary = lib">
                <FluentIcon name="wand" /> 刮削元数据
              </button>
            </div>

            <Transition name="fade-slide">
              <div v-if="expandedPaths.has(lib.id)" class="library-card-paths">
                <div
                  v-for="path in lib.paths"
                  :key="path.raw"
                  class="library-path-row"
                >
                  <span
                    class="status-dot"
                    :class="isPathOnline(path) ? 'is-online' : 'is-offline'"
                  ></span>
                  <div class="library-path-text">
                    <div class="path-raw">
                      <span :class="isPathOnline(path) ? 'success' : 'error'">
                        {{ isPathOnline(path) ? '在线' : '离线' }}
                      </span>
                      {{ path.raw }}
                    </div>
                    <div class="muted small path-resolved">{{ path.resolved }}</div>
                  </div>
                </div>
              </div>
            </Transition>
          </div>
        </article>

        <button
          v-if="canWriteConfig"
          type="button"
          class="library-add-card"
          @click="openCreateLibrary"
        >
          <div class="library-add-card-inner">
            <span class="add-card-icon">
              <FluentIcon name="plus" />
            </span>
            <strong>添加游戏库</strong>
            <span class="muted small">挂载一个或多个只读目录源</span>
          </div>
        </button>
      </div>
    </template>

    <template v-else-if="tab === 'plugins'">
      <p v-if="pluginError" class="notice error" role="alert">
        {{ pluginError }}
        <button v-if="!pluginReport" type="button" @click="loadPlugins()">重试</button>
      </p>
      <p v-if="pluginLoading && !pluginReport" class="muted" role="status">正在加载插件…</p>
      <section v-if="network" class="panel surface scrape-panel">
        <h2>全局网络配置</h2>
        <form class="scrape-settings" @submit.prevent="saveNetwork">
          <label>
            代理地址（可选）
            <input v-model="proxyInput" type="password" autocomplete="new-password" spellcheck="false"
              :disabled="networkBusy || clearProxy"
              :placeholder="network.proxy_url ? '已配置，请输入完整地址' : 'HTTP、HTTPS 或 SOCKS5'">
          </label>
          <template v-if="network.proxy_url">
            <p class="muted small">当前地址 {{ network.proxy_url }}。保存时请重新输入完整代理地址，或选择清空。</p>
            <label class="scrape-check"><input v-model="clearProxy" type="checkbox" :disabled="networkBusy"> 清空代理</label>
          </template>
          <label>
            请求超时（秒）
            <input v-model.number="timeout" type="number" required min="3" max="60" step="1" :disabled="networkBusy">
          </label>
          <p v-if="networkError" class="error small" role="alert">{{ networkError }}</p>
          <div class="actions">
            <button type="submit" class="primary" :disabled="networkBusy">{{ networkBusy ? '正在保存…' : '保存网络配置' }}</button>
          </div>
        </form>
      </section>

      <section v-if="pluginReport" class="scrape-section" aria-label="插件列表">
        <div v-if="pluginReport.errors.length" class="notice error" role="alert">
          <strong><FluentIcon name="alert" /> {{ pluginReport.errors.length }} 个插件加载异常</strong>
          <ul>
            <li v-for="(issue, index) in pluginReport.errors" :key="index">
              {{ issue.id }}（{{ pluginSources[issue.source] }}） · {{ issue.message }}
            </li>
          </ul>
        </div>
        <p v-if="!pluginReport.plugins.length" class="muted">暂无可用插件。</p>
        <article v-for="plugin in pluginReport.plugins" :key="plugin.manifest.id" class="panel surface scrape-panel">
          <template v-for="draft in [pluginDrafts[plugin.manifest.id]]" :key="plugin.manifest.id">
            <div class="scrape-heading">
              <div>
                <h2>{{ plugin.manifest.name }} <span class="muted small">{{ plugin.manifest.version }}</span></h2>
                <p v-if="plugin.manifest.description" class="muted">{{ plugin.manifest.description }}</p>
                <div class="actions">
                  <span class="chip">{{ pluginSources[plugin.source] }}</span>
                  <span v-for="capability in plugin.manifest.capabilities" :key="capability" class="chip">
                    {{ pluginCapabilities[capability] }}
                  </span>
                </div>
              </div>
              <label class="scrape-check">
                <input type="checkbox" role="switch" :checked="plugin.settings.enabled"
                  :disabled="draft.busy || pluginLoading" @change="togglePlugin(plugin, $event)">
                {{ plugin.settings.enabled ? '已启用' : '已停用' }}
              </label>
            </div>
            <details v-if="plugin.manifest.settings.length">
              <summary>插件参数</summary>
              <form class="scrape-settings" @submit.prevent="savePlugin(plugin)">
                <div v-for="field in plugin.manifest.settings" :key="field.key">
                  <label v-if="field.type === 'boolean'" class="scrape-check">
                    <input v-model="draft.values[field.key]" type="checkbox" :disabled="draft.busy || pluginLoading">
                    {{ field.label }}
                  </label>
                  <label v-else-if="field.type === 'select'">
                    {{ field.label }}
                    <select v-model="draft.values[field.key]" :disabled="draft.busy || pluginLoading">
                      <option disabled value="">请选择</option>
                      <option v-for="option in field.options" :key="option.value" :value="option.value">{{ option.label }}</option>
                    </select>
                  </label>
                  <div v-else-if="field.type === 'secret'" class="scrape-secret">
                    <label>
                      {{ field.label }}
                      <input v-model="draft.values[field.key]" type="password" autocomplete="new-password"
                        :disabled="draft.busy || pluginLoading || draft.clear.includes(field.key)"
                        :placeholder="draft.clear.includes(field.key) ? '保存时清空' : secretConfigured(plugin, field.key) ? '已配置' : '未配置'">
                    </label>
                    <button v-if="draft.clear.includes(field.key)" type="button" :disabled="draft.busy || pluginLoading"
                      @click="draft.clear = draft.clear.filter(key => key !== field.key)">撤销清空</button>
                    <button v-else type="button" :disabled="draft.busy || pluginLoading"
                      @click="draft.values[field.key] = ''; draft.clear.push(field.key)">清空</button>
                  </div>
                  <label v-else>
                    {{ field.label }}
                    <input v-model="draft.values[field.key]" type="text" :disabled="draft.busy || pluginLoading">
                  </label>
                  <p v-if="field.description" class="muted small">{{ field.description }}</p>
                </div>
                <div class="actions">
                  <button type="submit" class="primary" :disabled="draft.busy || pluginLoading">保存配置</button>
                </div>
              </form>
            </details>
            <div class="actions">
              <button type="button" :disabled="draft.busy || pluginLoading" @click="testPlugin(plugin)">测试连接</button>
            </div>
            <p v-if="draft.test" class="notice small" :class="draft.test.ok ? 'success' : 'error'" role="status">
              {{ draft.test.ok ? '连接成功' : '测试失败' }} · {{ draft.test.message }} · {{ draft.test.duration_ms }} 毫秒
            </p>
            <p v-if="draft.error" class="error small" role="alert">{{ draft.error }}</p>
          </template>
        </article>
      </section>

      <section class="panel surface scrape-panel">
        <div class="scrape-heading">
          <h2>批量刮削任务</h2>
          <button type="button" :disabled="jobsLoading" @click="loadJobs">
            <FluentIcon name="refresh" /> 刷新任务
          </button>
        </div>
        <p v-if="jobsError" class="notice error" role="alert">{{ jobsError }}</p>
        <p v-if="!jobsLoaded && jobsLoading" class="muted" role="status">正在读取任务…</p>
        <p v-if="jobsLoaded && !jobs.length" class="muted">暂无批量刮削任务。</p>
        <article v-for="{ job, detail, counts } in jobRows" :key="job.id" class="notice scrape-job">
          <div class="scrape-heading">
            <div>
              <h3>{{ catalog.libraries.find(library => library.id === job.library_id)?.name ?? job.library_id }}</h3>
              <span class="muted small">{{ formatTime(job.created_at) }} · {{ jobStatuses[job.status] }}</span>
            </div>
            <button v-if="isActiveJob(job)" type="button" :disabled="cancelling.includes(job.id)" @click="cancelJob(job)">
              {{ cancelling.includes(job.id) ? '正在取消…' : '取消任务' }}
            </button>
          </div>
          <progress :value="job.processed" :max="job.total || 1" aria-label="处理进度"></progress>
          <div class="scrape-heading small">
            <span>已处理 {{ job.processed }} / {{ job.total }}</span>
            <div v-if="detail" class="scrape-counts">
              <span v-for="(label, status) in itemStatuses" :key="status">{{ label }} {{ counts[status] }}</span>
            </div>
          </div>
          <details>
            <summary>游戏明细</summary>
            <ul v-if="detail?.items.length" class="scrape-items">
              <li v-for="item in detail.items" :key="item.item_id">
                <RouterLink :to="`/games/${encodeURIComponent(item.item_id)}`">{{ item.item_id }}</RouterLink>
                · {{ itemStatuses[item.status] }}
                <div v-for="(warning, index) in item.warnings" :key="index" class="muted small">{{ warning }}</div>
              </li>
            </ul>
            <p v-else class="muted small">{{ detail ? '暂无已处理的游戏。' : '任务详情暂不可用。' }}</p>
          </details>
        </article>
      </section>
    </template>

    <template v-else>
      <p v-if="usersLoaded" class="muted user-summary">
        共 {{ userStats.total }} 个账户 · {{ userStats.adminCount }} 位管理员 · {{ userStats.memberCount }} 位普通用户
      </p>
      <p v-else class="muted">正在加载用户列表…</p>

      <section
        v-for="user in users"
        :key="user.id"
        class="surface panel user-card"
        :class="{ 'is-disabled': user.disabled }"
      >
        <div class="user-card-main">
          <div class="user-card-identity">
            <div class="user-card-title">
              <h2>{{ user.display_name || user.username }}</h2>
              <span class="muted small">@{{ user.username }}</span>
              <span :class="['role-badge', user.role === 'admin' ? 'badge-admin' : 'badge-user']">
                {{ user.role === 'admin' ? '超级管理员' : '普通用户' }}
              </span>
              <span :class="['status-badge', user.disabled ? 'status-disabled' : 'status-active']">
                {{ user.disabled ? '已禁用' : '正常' }}
              </span>
              <span v-if="isSelf(user)" class="role-badge badge-self">当前账户</span>
            </div>
            <p class="muted small user-card-meta">
              游戏库权限：{{ libraryAccessText(user) }} · 活跃会话：{{ user.active_session_count }}
            </p>
          </div>

          <div class="actions user-card-actions">
            <button @click="editingUser = user; userEditor = true">
              编辑
            </button>
            <button @click="resettingUser = user">
              重置密码
            </button>
            <button
              :disabled="busy || (!user.disabled && (isSelf(user) || isLastEnabledAdmin(user)))"
              :title="!user.disabled ? disableReason(user) : ''"
              @click="toggleUserDisabled(user)"
            >
              {{ user.disabled ? '启用' : '禁用' }}
            </button>
            <button
              class="danger-button"
              :disabled="busy || isSelf(user) || isLastEnabledAdmin(user)"
              :title="deleteReason(user)"
              @click="deletingUser = user"
            >
              删除
            </button>
          </div>
        </div>
      </section>
    </template>

    <p v-if="error" class="error console-error" role="alert">{{ error }}</p>

    <LibraryScrapeDialog
      v-if="scrapingLibrary"
      :library="scrapingLibrary"
      @close="scrapingLibrary = null"
    />

    <LibraryEditorDialog
      v-if="editor"
      :library="editing"
      @close="editor = false"
      @saved="changed"
      @edit-image="openImageFromEditor"
    />

    <LibraryImageDialog
      v-if="imageEditing"
      :library="imageEditing"
      @close="imageEditing = null"
      @updated="coverUpdated"
    />

    <UserEditorDialog
      v-if="userEditor"
      :user="editingUser"
      :libraries="catalog.libraries"
      :is-self="editingUser ? isSelf(editingUser) : false"
      :is-last-admin="editingUser ? isLastEnabledAdmin(editingUser) : false"
      @close="userEditor = false; editingUser = null"
      @saved="userSaved"
    />

    <ResetPasswordDialog
      v-if="resettingUser"
      :user="resettingUser"
      @close="resettingUser = null"
      @saved="passwordResetDone"
    />

    <div v-if="deleting" class="modal-overlay" @click.self="deleting = null">
      <section class="modal-surface" role="dialog" aria-modal="true" aria-label="删除游戏库">
        <h2>删除 {{ deleting.name }}？</h2>
        <p>仅从配置中移除游戏库，不会删除硬盘上的游戏文件或元数据。</p>
        <div class="actions end">
          <button @click="deleting = null">取消</button>
          <button class="danger-button" :disabled="busy" @click="removeLibrary">确认删除</button>
        </div>
      </section>
    </div>

    <div v-if="deletingUser" class="modal-overlay" @click.self="deletingUser = null">
      <section class="modal-surface" role="dialog" aria-modal="true" aria-label="删除用户">
        <h2>删除用户 {{ deletingUser.display_name || deletingUser.username }}？</h2>
        <p>删除后该账号（@{{ deletingUser.username }}）的所有活跃会话将被立即吊销，且无法恢复。</p>
        <div class="actions end">
          <button @click="deletingUser = null">取消</button>
          <button class="danger-button" :disabled="busy" @click="removeUser">确认删除</button>
        </div>
      </section>
    </div>
  </div>
</template>

<style scoped>
.scrape-section, .scrape-panel, .scrape-settings, .scrape-job { display: grid; gap: 12px; }
.scrape-panel { margin-bottom: 16px; border-radius: 12px; overflow-wrap: anywhere; }
.scrape-section { margin-bottom: 16px; }
.scrape-section .scrape-panel { margin-bottom: 0; }
.scrape-panel h2, .scrape-panel h3, .scrape-panel p, .scrape-panel label { margin: 0; }
.scrape-heading { display: flex; flex-wrap: wrap; justify-content: space-between; align-items: center; gap: 12px; }
.scrape-settings { max-width: 660px; }
.scrape-panel details > form { margin-top: 12px; }
.scrape-panel summary { cursor: pointer; }
.scrape-panel details p { margin-top: 6px; }
.scrape-check { display: flex; align-items: center; gap: 8px; }
.scrape-check input { width: auto; margin: 0; }
.scrape-secret { display: grid; grid-template-columns: minmax(0, 1fr) auto; align-items: end; gap: 8px; }
.scrape-job progress { width: 100%; height: 8px; accent-color: var(--accent); }
.scrape-counts { display: flex; flex-wrap: wrap; gap: 12px; }
.scrape-items { max-height: 260px; overflow: auto; padding-inline-start: 24px; }
.scrape-items li + li { margin-top: 6px; }
</style>
