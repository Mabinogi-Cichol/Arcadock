<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from 'vue'
import {
  api,
  ApiError,
  type AdminUser,
  type Library,
  type LibraryAccessMode,
  type UserRole,
} from '../api'
import { errorMessage, toast } from '../state/catalog'
import FluentIcon from './FluentIcon.vue'

const props = defineProps<{
  user: AdminUser | null
  libraries: Library[]
  isSelf: boolean
  isLastAdmin: boolean
}>()

const emit = defineEmits<{
  close: []
  saved: []
}>()

const isEdit = computed(() => props.user !== null)
const username = ref(props.user?.username ?? '')
const displayName = ref(props.user?.display_name ?? '')
const password = ref('')
const role = ref<UserRole>(props.user?.role ?? 'user')
const disabled = ref(props.user?.disabled ?? false)
const accessMode = ref<LibraryAccessMode>(props.user?.library_access.mode ?? 'selected')
const selectedLibraryIds = ref<string[]>([...(props.user?.library_access.library_ids ?? [])])
const busy = ref(false)
const error = ref('')

const knownLibraryIds = computed(() => new Set(props.libraries.map(lib => lib.id)))

const removedLibraryIds = computed(() =>
  selectedLibraryIds.value.filter(id => !knownLibraryIds.value.has(id))
)

const cannotDemote = computed(() => props.isLastAdmin && role.value === 'admin')

function onKey(event: KeyboardEvent) {
  if (event.key === 'Escape') emit('close')
}

onMounted(() => document.addEventListener('keydown', onKey))
onUnmounted(() => document.removeEventListener('keydown', onKey))

function toggleLibrary(id: string) {
  const index = selectedLibraryIds.value.indexOf(id)
  if (index >= 0) {
    selectedLibraryIds.value.splice(index, 1)
  } else {
    selectedLibraryIds.value.push(id)
  }
}

async function submit() {
  error.value = ''
  const trimmedUsername = username.value.trim()
  if (!isEdit.value && !/^[a-zA-Z0-9][a-zA-Z0-9._-]{1,31}$/.test(trimmedUsername)) {
    error.value = '用户名须为 2–32 位字母、数字、点、下划线或连字符，且以字母或数字开头。'
    return
  }
  if (!isEdit.value && (password.value.length < 8 || password.value.length > 128)) {
    error.value = '初始密码长度须在 8–128 位之间。'
    return
  }

  const libraryAccess =
    role.value === 'admin'
      ? { mode: 'all' as LibraryAccessMode, library_ids: [] }
      : {
          mode: accessMode.value,
          library_ids: accessMode.value === 'selected' ? [...selectedLibraryIds.value] : [],
        }

  busy.value = true
  try {
    if (isEdit.value && props.user) {
      await api.updateUser(props.user.id, {
        display_name: displayName.value.trim() || undefined,
        role: role.value,
        disabled: disabled.value,
        library_access: libraryAccess,
      })
      toast('用户信息已更新')
    } else {
      await api.createUser({
        username: trimmedUsername,
        display_name: displayName.value.trim() || undefined,
        password: password.value,
        role: role.value,
        disabled: false,
        library_access: libraryAccess,
      })
      toast('用户已创建')
    }
    emit('saved')
  } catch (e) {
    if (e instanceof ApiError) {
      if (e.code === 'USERNAME_EXISTS') {
        error.value = '该用户名已存在，请换一个用户名。'
        return
      }
      if (e.code === 'LAST_ADMIN_FORBIDDEN') {
        error.value = '系统至少需要保留一个启用的超级管理员。'
        return
      }
      if (e.code === 'SELF_OPERATION_FORBIDDEN') {
        error.value = '不能禁用或删除当前登录的管理员账号。'
        return
      }
      if (e.code === 'INVALID_PASSWORD') {
        error.value = '初始密码长度须在 8–128 位之间。'
        return
      }
      if (e.code === 'INVALID_USERNAME') {
        error.value = '用户名格式无效。'
        return
      }
    }
    error.value = errorMessage(e)
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <div class="modal-overlay" @click.self="emit('close')">
    <section
      class="modal-surface user-dialog"
      role="dialog"
      aria-modal="true"
      :aria-label="isEdit ? '编辑用户' : '新建用户'"
    >
      <header class="dialog-heading">
        <div>
          <h2>{{ isEdit ? `编辑用户 · ${user?.username}` : '新建用户' }}</h2>
          <p class="muted small">配置账号角色与可访问的游戏库范围。</p>
        </div>
        <button type="button" class="icon-button" aria-label="关闭" @click="emit('close')">
          <FluentIcon name="close" />
        </button>
      </header>

      <form class="dialog-form" @submit.prevent="submit">
        <label>
          用户名
          <input
            v-model="username"
            type="text"
            :readonly="isEdit"
            :required="!isEdit"
            placeholder="例如：deck"
          >
        </label>
        <p v-if="isEdit" class="muted small field-hint">用户名创建后不可更改。</p>

        <label>
          显示名称 <span class="muted">（可选）</span>
          <input
            v-model="displayName"
            type="text"
            placeholder="例如：Steam Deck"
          >
        </label>

        <label v-if="!isEdit">
          初始密码 <span class="muted">（至少 8 位）</span>
          <input
            v-model="password"
            type="password"
            autocomplete="new-password"
            required
            placeholder="请输入初始密码"
          >
        </label>

        <fieldset class="choice-group">
          <legend class="field-label">角色</legend>
          <div class="radio-row">
            <label class="radio-item" :class="{ disabled: cannotDemote }">
              <input
                v-model="role"
                type="radio"
                value="user"
                :disabled="cannotDemote"
              >
              <span>普通用户</span>
            </label>
            <label class="radio-item">
              <input
                v-model="role"
                type="radio"
                value="admin"
              >
              <span>超级管理员</span>
            </label>
          </div>
          <p v-if="cannotDemote" class="muted small field-hint">
            当前为最后一个启用的超级管理员，无法降级为普通用户。
          </p>
        </fieldset>

        <fieldset v-if="role === 'user'" class="choice-group">
          <legend class="field-label">游戏库权限</legend>
          <div class="radio-row">
            <label class="radio-item">
              <input v-model="accessMode" type="radio" value="all">
              <span>全部游戏库</span>
            </label>
            <label class="radio-item">
              <input v-model="accessMode" type="radio" value="selected">
              <span>指定游戏库</span>
            </label>
          </div>

          <div v-if="accessMode === 'selected'" class="library-checklist">
            <p v-if="!libraries.length && !removedLibraryIds.length" class="muted small">
              暂无可选游戏库。
            </p>
            <label
              v-for="lib in libraries"
              :key="lib.id"
              class="check library-check-item"
            >
              <input
                type="checkbox"
                :checked="selectedLibraryIds.includes(lib.id)"
                @change="toggleLibrary(lib.id)"
              >
              <span>{{ lib.name }}</span>
              <span class="muted small">({{ lib.id }})</span>
            </label>
            <label
              v-for="staleId in removedLibraryIds"
              :key="staleId"
              class="check library-check-item removed-library-item"
            >
              <input
                type="checkbox"
                checked
                @change="toggleLibrary(staleId)"
              >
              <span>{{ staleId }}</span>
              <span class="role-badge badge-warning">已移除</span>
            </label>
          </div>
        </fieldset>
        <p v-else class="muted small field-hint">
          超级管理员默认拥有全部游戏库访问权与控制台权限。
        </p>

        <p v-if="error" class="error small" role="alert">{{ error }}</p>

        <div class="actions end">
          <button type="button" @click="emit('close')">取消</button>
          <button type="submit" class="primary" :disabled="busy">
            {{ busy ? '正在保存…' : isEdit ? '保存修改' : '创建用户' }}
          </button>
        </div>
      </form>
    </section>
  </div>
</template>
