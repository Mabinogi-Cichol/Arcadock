<script setup lang="ts">
import { ref } from 'vue'
import { useRouter } from 'vue-router'
import { ApiError } from '../api'
import { setup } from '../state/auth'
import { accountError, usernameHint, validUsername, validPassword, passwordHint } from '../utils/validation'
import { catalog, refreshCatalog } from '../state/catalog'
import { toast } from '../state/toast'
import { isDarkTheme, toggleTheme } from '../utils/theme'
import FluentIcon from '../components/FluentIcon.vue'

const router = useRouter()

const username = ref('admin')
const displayName = ref('')
const password = ref('')
const confirmPassword = ref('')
const busy = ref(false)
const error = ref('')

async function submit() {
  error.value = ''
  const trimmedUser = username.value.trim()
  if (!validUsername(trimmedUser)) {
    error.value = usernameHint
    return
  }
  if (!validPassword(password.value)) {
    error.value = passwordHint
    return
  }
  if (password.value !== confirmPassword.value) {
    error.value = '两次输入的密码不一致。'
    return
  }

  busy.value = true
  try {
    await setup({
      username: trimmedUser,
      display_name: displayName.value.trim() || undefined,
      password: password.value,
    })
    await refreshCatalog()
    toast('超级管理员账户已创建')
    await router.replace(catalog.libraries.length === 0 && catalog.overview?.config_writable
      ? { path: '/console', query: { tab: 'libraries', create: '1' } }
      : '/')
  } catch (e) {
    if (e instanceof ApiError && e.code === 'ALREADY_INITIALIZED') {
      error.value = '实例已完成初始化，正在跳转登录页…'
      await router.replace('/login')
      return
    }
    error.value = accountError(e, { INVALID_USERNAME: '用户名格式无效，请检查后重试。' })
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <div class="auth-page">
    <div class="auth-theme-toggle">
      <button
        type="button"
        class="topbar-icon-btn"
        :aria-label="isDarkTheme ? '切换浅色主题' : '切换深色主题'"
        :title="isDarkTheme ? '切换浅色主题' : '切换深色主题'"
        @click="toggleTheme"
      >
        <FluentIcon :name="isDarkTheme ? 'sun' : 'moon'" />
      </button>
    </div>

    <div class="auth-container">
      <header class="auth-brand">
        <div class="auth-brand-title">
          <FluentIcon name="brand" />
          <span>Arcadock</span>
        </div>
        <p class="auth-brand-subtitle">初始化管理员账户 (1/1)</p>
      </header>

      <section class="auth-card modal-surface">
        <h1>欢迎使用 Arcadock</h1>
        <p class="muted auth-card-desc">请创建首个超级管理员账户以保护你的私有游戏库。</p>

        <form class="auth-form" @submit.prevent="submit">
          <label>
            用户名
            <input
              v-model="username"
              type="text"
              autocomplete="username"
              required
              placeholder="admin"
            >
          </label>

          <label>
            显示名称 <span class="muted">（可选）</span>
            <input
              v-model="displayName"
              type="text"
              autocomplete="name"
              placeholder="管理员"
            >
          </label>

          <label>
            密码 <span class="muted">（至少 8 位）</span>
            <input
              v-model="password"
              type="password"
              autocomplete="new-password"
              required
              placeholder="请输入密码"
            >
          </label>

          <label>
            确认密码
            <input
              v-model="confirmPassword"
              type="password"
              autocomplete="new-password"
              required
              placeholder="请再次输入密码"
            >
          </label>

          <p v-if="error" class="error small auth-error" role="alert">{{ error }}</p>

          <button type="submit" class="primary auth-submit" :disabled="busy">
            {{ busy ? '正在创建…' : '创建管理员并进入游戏库' }}
          </button>
        </form>
      </section>

      <p class="auth-footnote muted small">无需配置 ARCADOCK_ADMIN_TOKEN 即可管理游戏库与用户</p>
    </div>
  </div>
</template>

<style scoped src="./auth.css"></style>
