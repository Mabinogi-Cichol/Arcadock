<script setup lang="ts">
import { onMounted, onUnmounted, ref } from 'vue'
import { ApiError } from '../api'
import { changePassword } from '../state/auth'
import { errorMessage, toast } from '../state/catalog'
import FluentIcon from './FluentIcon.vue'

const emit = defineEmits<{ close: [] }>()

const currentPassword = ref('')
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
  if (!currentPassword.value) {
    error.value = '请输入当前密码。'
    return
  }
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
    await changePassword({
      current_password: currentPassword.value,
      new_password: newPassword.value,
    })
    toast('密码已修改，其他设备会话已退出')
    emit('close')
  } catch (e) {
    if (e instanceof ApiError && e.code === 'INVALID_PASSWORD') {
      error.value = '当前密码错误或新密码不符合长度要求。'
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
      aria-label="修改密码"
    >
      <header class="dialog-heading">
        <div>
          <h2>修改密码</h2>
          <p class="muted small">修改后，当前账号的其他设备将被强制下线。</p>
        </div>
        <button type="button" class="icon-button" aria-label="关闭" @click="emit('close')">
          <FluentIcon name="close" />
        </button>
      </header>

      <form class="dialog-form" @submit.prevent="submit">
        <label>
          当前密码
          <input
            v-model="currentPassword"
            type="password"
            autocomplete="current-password"
            required
            placeholder="请输入当前密码"
          >
        </label>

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
            {{ busy ? '正在保存…' : '保存新密码' }}
          </button>
        </div>
      </form>
    </section>
  </div>
</template>
