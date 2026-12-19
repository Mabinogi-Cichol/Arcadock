<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { api, type AdminLibrary, type AdminLibraryPath, type AdminUser } from '../api'
import { auth } from '../state/auth'
import { catalog, errorMessage, refreshCatalog, toast } from '../state/catalog'
import { formatSize, formatTime } from '../utils/format'
import LibraryCover from '../components/LibraryCover.vue'
import LibraryEditorDialog from '../components/LibraryEditorDialog.vue'
import LibraryImageDialog from '../components/LibraryImageDialog.vue'
import UserEditorDialog from '../components/UserEditorDialog.vue'
import ResetPasswordDialog from '../components/ResetPasswordDialog.vue'
import FluentIcon from '../components/FluentIcon.vue'

const route = useRoute()
const router = useRouter()

const tab = computed<'overview' | 'libraries' | 'users'>(() => {
  if (route.query.tab === 'libraries') return 'libraries'
  if (route.query.tab === 'users') return 'users'
  return 'overview'
})

const libraries = ref<AdminLibrary[]>([])
const users = ref<AdminUser[]>([])
const usersLoaded = ref(false)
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
