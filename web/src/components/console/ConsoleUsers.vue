<script setup lang="ts">
import { computed, onActivated, ref } from 'vue'
import { api, type AdminUser } from '../../api'
import { auth } from '../../state/auth'
import { catalog } from '../../state/catalog'
import { toast } from '../../state/toast'
import { accountError } from '../../utils/validation'
import ConfirmDialog from '../ConfirmDialog.vue'
import FluentIcon from '../FluentIcon.vue'
import ResetPasswordDialog from '../ResetPasswordDialog.vue'
import UserEditorDialog from '../UserEditorDialog.vue'
import ConsoleHeading from './ConsoleHeading.vue'

const busy = ref(false)
const error = ref('')
const users = ref<AdminUser[]>([])
const usersLoaded = ref(false)
const userEditor = ref(false)
const editingUser = ref<AdminUser | null>(null)
const resettingUser = ref<AdminUser | null>(null)
const deletingUser = ref<AdminUser | null>(null)
const disablingUser = ref<AdminUser | null>(null)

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

async function loadUsers() {
  try {
    users.value = (await api.adminUsers()).users
    usersLoaded.value = true
    error.value = ''
  } catch (e) {
    error.value = accountError(e)
  }
}

onActivated(() => {
  if (!busy.value) void loadUsers()
})

async function userSaved() {
  userEditor.value = false
  editingUser.value = null
  await loadUsers()
}

async function passwordResetDone() {
  resettingUser.value = null
  await loadUsers()
}

function requestStatusChange(user: AdminUser) {
  if (user.disabled) {
    void toggleUserDisabled(user)
    return
  }
  error.value = ''
  disablingUser.value = user
}

async function toggleUserDisabled(user: AdminUser) {
  if (busy.value || (!user.disabled && (isSelf(user) || isLastEnabledAdmin(user)))) return
  busy.value = true
  error.value = ''
  try {
    await api.updateUser(user.id, {
      display_name: user.display_name || undefined,
      role: user.role,
      disabled: !user.disabled,
      library_access: user.library_access,
    })
    disablingUser.value = null
    toast(user.disabled ? `已启用 ${user.display_name || user.username}` : `已禁用 ${user.display_name || user.username}`)
    await loadUsers()
  } catch (e) {
    error.value = accountError(e)
  } finally {
    busy.value = false
  }
}

async function removeUser() {
  if (!deletingUser.value || busy.value) return
  busy.value = true
  error.value = ''
  try {
    const targetName = deletingUser.value.display_name || deletingUser.value.username
    await api.deleteUser(deletingUser.value.id)
    deletingUser.value = null
    toast(`已删除用户 ${targetName}`)
    await loadUsers()
  } catch (e) {
    error.value = accountError(e)
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <ConsoleHeading title="用户管理">
    <button class="primary" @click="editingUser = null; userEditor = true">
      <FluentIcon name="plus" /> 新建用户
    </button>
  </ConsoleHeading>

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
          @click="requestStatusChange(user)"
        >
          {{ user.disabled ? '启用' : '禁用' }}
        </button>
        <button
          class="danger-button"
          :disabled="busy || isSelf(user) || isLastEnabledAdmin(user)"
          :title="deleteReason(user)"
          @click="deletingUser = user; error = ''"
        >
          删除
        </button>
      </div>
    </div>
  </section>

  <p v-if="error && !deletingUser && !disablingUser" class="error console-error" role="alert">{{ error }}</p>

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

  <ConfirmDialog
    v-if="disablingUser"
    label="禁用用户"
    :title="`禁用用户 ${disablingUser.display_name || disablingUser.username}？`"
    confirm-text="确认禁用"
    :busy="busy"
    :error="error"
    @close="disablingUser = null; error = ''"
    @confirm="toggleUserDisabled(disablingUser)"
  >
    禁用后该账号（@{{ disablingUser.username }}）将无法登录；当前活跃会话将被立即吊销，可能中断正在进行的下载。
  </ConfirmDialog>

  <ConfirmDialog
    v-if="deletingUser"
    label="删除用户"
    :title="`删除用户 ${deletingUser.display_name || deletingUser.username}？`"
    :busy="busy"
    :error="error"
    @close="deletingUser = null; error = ''"
    @confirm="removeUser"
  >
    删除后该账号（@{{ deletingUser.username }}）的所有活跃会话将被立即吊销，且无法恢复。
  </ConfirmDialog>
</template>

<style scoped>
.user-summary {
  margin: -10px 0 16px;
  font-size: 13px;
}

.user-card {
  margin-top: 14px;
}

.user-card.is-disabled {
  opacity: 0.72;
}

.user-card-main {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  flex-wrap: wrap;
}

.user-card-identity {
  min-width: 0;
  flex: 1 1 260px;
}

.user-card-title {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}

.user-card-title h2 {
  margin: 0;
}

.user-card-meta {
  margin: 8px 0 0;
  overflow-wrap: anywhere;
}

.user-card-actions {
  flex: none;
}

@media (max-width: 560px) {
  .user-card-actions {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    width: 100%;
  }
}
</style>
