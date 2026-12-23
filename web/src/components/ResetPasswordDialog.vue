<script setup lang="ts">
import BaseModal from './BaseModal.vue'
import { ref } from 'vue'
import { api, type AdminUser } from '../api'
import { accountError, validPassword, passwordHint } from '../utils/validation'
import { toast } from '../state/toast'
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

async function submit() {
  error.value = ''
  if (!validPassword(newPassword.value)) {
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
    error.value = accountError(e)
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <BaseModal class="auth-dialog" aria-label="重置密码" @close="emit('close')">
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
  </BaseModal>
</template>

<style scoped>
.dialog-notice {
  margin: 14px 0 0;
  line-height: 1.5;
}
</style>
