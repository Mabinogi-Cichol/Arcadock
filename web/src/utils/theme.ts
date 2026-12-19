import { ref } from 'vue'

const THEME_KEY = 'arcadock.theme'

function resolveInitialTheme(): boolean {
  const saved = localStorage.getItem(THEME_KEY)
  if (saved === 'dark') return true
  if (saved === 'light') return false
  return !window.matchMedia('(prefers-color-scheme: light)').matches
}

export const isDarkTheme = ref(resolveInitialTheme())

export function applyTheme(dark = isDarkTheme.value) {
  isDarkTheme.value = dark
  const value = dark ? 'dark' : 'light'
  document.documentElement.dataset.theme = value
  localStorage.setItem(THEME_KEY, value)
}

export function toggleTheme() {
  applyTheme(!isDarkTheme.value)
}

// 启动时立即应用一次主题，避免首屏闪烁
applyTheme(isDarkTheme.value)
