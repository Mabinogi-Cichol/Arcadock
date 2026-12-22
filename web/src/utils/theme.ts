import { ref } from 'vue'
import type { UserPreferences } from '../api'

const THEME_KEY = 'arcadock.theme'
const systemLight = window.matchMedia('(prefers-color-scheme: light)')
const saved = localStorage.getItem(THEME_KEY)
let savedTheme: UserPreferences['theme'] = saved === 'dark' || saved === 'light' ? saved : 'system'

export const themePreference = ref(savedTheme)
export const isDarkTheme = ref(false)

function renderTheme() {
  const theme = themePreference.value
  isDarkTheme.value = theme === 'system' ? !systemLight.matches : theme === 'dark'
  document.documentElement.dataset.theme = isDarkTheme.value ? 'dark' : 'light'
}

export function applyTheme(theme: UserPreferences['theme'], persist = true) {
  themePreference.value = theme
  renderTheme()
  if (persist) {
    savedTheme = theme
    localStorage.setItem(THEME_KEY, theme)
  }
}

export function restoreTheme() {
  applyTheme(savedTheme, false)
}

export function toggleTheme() {
  applyTheme(isDarkTheme.value ? 'light' : 'dark')
}

systemLight.addEventListener('change', renderTheme)
renderTheme()
