<script setup lang="ts">
import { onMounted, onUnmounted, ref } from 'vue'
import { api, ApiError, type AdminUser } from '../api'
import { errorMessage, toast } from '../state/catalog'
import FluentIcon from './FluentIcon.vue'

const props = defineProps<{
  user: AdminUser
}>()

const emit = defineEmits<{
  close: []
  saved: []
}>()

const newPassword = ref('')
const confirmPassword = ref('')
const busy = ref(false)
const error = ref('')

function onKey(event: KeyboardEvent) {
  if (event.key === 'Escape') emit('close')
}

onMounted(() => document.addEventListener('keydown', onKey))
onUnmounted(() => document.removeEventListener('keydown', onKey))

async function submit() {
  error.value = ''
  if (newPassword.value.length < 8 || newPassword.value.length > 128) {
    error.value = '新密码长度须在 8–128 位之间。'
    return
  }
  if (newPassword.value !== confirmPassword.value) {
    error.value = '两次输入的新密码不一致。'
    return
  }

  busy.value = true
  try {
    await api.resetUserPassword(props.user.id, newPassword.value)
    toast(`已重置 ${props.user.display_name || props.user.username} 的密码`)
    emit('saved')
  } catch (e) {
    if (e instanceof ApiError && e.code === 'INVALID_PASSWORD') {
      error.value = '密码长度须在 8–128 位之间。'
      return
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
      class="modal-surface auth-dialog"
      role="dialog"
      aria-modal="true"
      aria-label="重置密码"
    >
      <header class="dialog-heading">
        <div>
          <h2>重置密码</h2>
          <p class="muted small">{{ user.display_name || user.username }}（@{{ user.username }}）</p>
        </div>
        <button type="button" class="icon-button" aria-label="关闭" @click="emit('close')">
          <FluentIcon name="close" />
        </button>
      </header>

      <p class="notice small dialog-notice">
        重置后该用户其他设备将被强制下线，需使用新密码重新登录。
      </p>

      <form class="dialog-form" @submit.prevent="submit">
        <label>
          新密码 <span class="muted">（至少 8 位）</span>
          <input
            v-model="newPassword"
            type="password"
            autocomplete="new-password"
            required
            placeholder="请输入新密码"
          >
        </label>

        <label>
          确认新密码
          <input
            v-model="confirmPassword"
            type="password"
            autocomplete="new-password"
            required
            placeholder="请再次输入新密码"
          >
        </label>

        <p v-if="error" class="error small" role="alert">{{ error }}</p>

        <div class="actions end">
          <button type="button" @click="emit('close')">取消</button>
          <button type="submit" class="primary" :disabled="busy">
            {{ busy ? '正在重置…' : '确认重置' }}
          </button>
        </div>
      </form>
    </section>
  </div>
</template>
