<script setup lang="ts">
import { ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { ApiError } from '../api'
import { login } from '../state/auth'
import { errorMessage, refreshCatalog } from '../state/catalog'
import { isDarkTheme, toggleTheme } from '../utils/theme'
import FluentIcon from '../components/FluentIcon.vue'

const route = useRoute()
const router = useRouter()

const username = ref('')
const password = ref('')
const rememberMe = ref(true)
const busy = ref(false)
const error = ref('')

function resolveRedirect(): string {
  const raw = route.query.redirect
  if (typeof raw !== 'string') return '/'
  if (!raw.startsWith('/') || raw.startsWith('//')) return '/'
  if (raw === '/login' || raw === '/setup') return '/'
  return raw
}

async function submit() {
  error.value = ''
  if (!username.value.trim() || !password.value) {
    error.value = '请输入用户名和密码。'
    return
  }

  busy.value = true
  try {
    await login({
      username: username.value.trim(),
      password: password.value,
      remember_me: rememberMe.value,
    })
    await refreshCatalog()
    await router.replace(resolveRedirect())
  } catch (e) {
    if (e instanceof ApiError) {
      if (e.code === 'INVALID_CREDENTIALS' || e.status === 401) {
        error.value = '用户名或密码错误'
        return
      }
      if (e.code === 'USER_DISABLED') {
        error.value = '该账号已被管理员禁用'
        return
      }
      if (e.code === 'RATE_LIMITED' || e.status === 429) {
        error.value = '登录失败次数过多，请稍后再试'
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
        <p class="auth-brand-subtitle">私有游戏库登录</p>
      </header>

      <section class="auth-card modal-surface">
        <form class="auth-form" @submit.prevent="submit">
          <label>
            用户名
            <input
              v-model="username"
              type="text"
              autocomplete="username"
              required
              placeholder="请输入用户名"
            >
          </label>

          <label>
            密码
            <input
              v-model="password"
              type="password"
              autocomplete="current-password"
              required
              placeholder="请输入密码"
            >
          </label>

          <label class="check auth-check">
            <input v-model="rememberMe" type="checkbox">
            <span>保持登录</span>
          </label>

          <p v-if="error" class="error small auth-error" role="alert">{{ error }}</p>

          <button type="submit" class="primary auth-submit" :disabled="busy">
            {{ busy ? '正在登录…' : '登录' }}
          </button>
        </form>
      </section>
    </div>
  </div>
</template>
