<script setup lang="ts">
import { ref } from 'vue'
import { catalog, errorMessage, verifyAdminToken } from '../state/catalog'
const token = ref(catalog.adminToken), busy = ref(false), error = ref('')
async function verify() {
  busy.value = true; error.value = ''
  try { await verifyAdminToken(token.value) } catch (e) { error.value = errorMessage(e) } finally { busy.value = false }
}
</script>
<template>
  <div class="surface panel auth-banner">
    <p v-if="catalog.adminEnabled === false">服务端未配置 ARCADOCK_ADMIN_TOKEN，当前管理功能已禁用</p>
    <form v-else @submit.prevent="verify">
      <label>管理员令牌<input v-model="token" type="password" autocomplete="off" placeholder="输入管理员令牌"></label>
      <label class="check"><input v-model="catalog.remember" type="checkbox">仅在本次浏览器会话暂存</label>
      <button class="primary" :disabled="busy || !token.trim()">{{ busy ? '验证中…' : '验证令牌' }}</button>
      <p v-if="error" class="error" role="alert">{{ error }}</p>
    </form>
  </div>
</template>
