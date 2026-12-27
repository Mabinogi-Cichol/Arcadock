<script setup lang="ts">
import BaseModal from './BaseModal.vue'
import { computed, ref } from 'vue'
import {
  api,
  type AdminUser,
  type Library,
  type LibraryAccessMode,
  type UserRole,
} from '../api'
import { accountError, usernameHint, validUsername, validPassword } from '../utils/validation'
import { toast } from '../state/toast'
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
const showPassword = ref(false)
const role = ref<UserRole>(props.user?.role ?? 'user')
const disabled = ref(props.user?.disabled ?? false)
const accessMode = ref<LibraryAccessMode>(props.user?.library_access.mode ?? 'all')
const selectedLibraryIds = ref<string[]>([...(props.user?.library_access.library_ids ?? [])])
const busy = ref(false)
const error = ref('')

const knownLibraryIds = computed(() => new Set(props.libraries.map(lib => lib.id)))

const removedLibraryIds = computed(() =>
  selectedLibraryIds.value.filter(id => !knownLibraryIds.value.has(id))
)

const cannotDemote = computed(() => props.isLastAdmin && role.value === 'admin')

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
  if (!isEdit.value && !validUsername(trimmedUsername)) {
    error.value = usernameHint
    return
  }
  if (!isEdit.value && (!validPassword(password.value))) {
    error.value = '初始密码长度须在 8–128 位之间。'
    return
  }

  if (role.value === 'user' && accessMode.value === 'selected' && !selectedLibraryIds.value.length) {
    error.value = '请至少勾选一个游戏库，或切换为「全部游戏库」。'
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
    error.value = accountError(e, { INVALID_PASSWORD: '初始密码长度须在 8–128 位之间。' })
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <BaseModal class="user-dialog" :aria-label="isEdit ? '编辑用户' : '新建用户'" @close="emit('close')">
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

      <div v-if="!isEdit">
        <label for="user-initial-password">初始密码 <span class="muted">（至少 8 位）</span></label>
        <div class="password-row">
          <input
            id="user-initial-password"
            v-model="password"
            :type="showPassword ? 'text' : 'password'"
            autocomplete="new-password"
            required
            placeholder="请输入初始密码"
          >
          <button type="button" @click="showPassword = !showPassword">
            {{ showPassword ? '隐藏密码' : '显示密码' }}
          </button>
        </div>
      </div>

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
  </BaseModal>
</template>

<style scoped>
.user-dialog {
  width: min(560px, 100%);
}

.password-row { display: flex; align-items: center; gap: 8px; margin-top: 6px; }
.password-row input { min-width: 0; margin: 0; }
.password-row button { flex: none; }

.field-hint {
  margin: -4px 0 2px;
}

.choice-group {
  border: 1px solid var(--stroke-subtle);
  border-radius: 10px;
  padding: 12px 14px;
  margin: 4px 0 0;
}

.choice-group legend {
  padding: 0 6px;
  margin: 0;
}

.radio-row {
  display: flex;
  flex-wrap: wrap;
  gap: 18px;
  margin-top: 4px;
}

.radio-item {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  font-weight: 500;
  cursor: pointer;
}

.radio-item.disabled {
  opacity: 0.55;
  cursor: not-allowed;
}

.radio-item input {
  margin: 0;
}

.library-checklist {
  margin-top: 12px;
  padding-top: 10px;
  border-top: 1px solid var(--stroke-subtle);
  display: grid;
  gap: 8px;
  max-height: 220px;
  overflow-y: auto;
}

.library-check-item {
  color: var(--text-primary);
  font-weight: 500;
}

.removed-library-item {
  color: var(--warning);
}
</style>
