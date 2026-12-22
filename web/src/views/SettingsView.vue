<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import { auth, updatePreferences } from '../state/auth'
import { errorMessage, toast } from '../state/catalog'
import { metadataLanguages } from '../utils/language'
import { applyTheme, restoreTheme, themePreference } from '../utils/theme'

const preferences = computed(() => auth.user?.preferences)
const language = ref('')
const fallback = ref('')
const theme = computed({
  get: () => themePreference.value,
  set: value => applyTheme(value, false),
})
const saving = ref(false)
const error = ref('')

watch(preferences, value => {
  if (!value) return
  language.value = value.metadata_language
  fallback.value = value.metadata_fallback_language === language.value ? '' : value.metadata_fallback_language
}, { immediate: true })

watch(language, value => {
  if (fallback.value === value) fallback.value = ''
})
onBeforeUnmount(restoreTheme)

async function save() {
  saving.value = true
  error.value = ''
  try {
    await updatePreferences({
      theme: theme.value,
      metadata_language: language.value,
      metadata_fallback_language: fallback.value,
    })
    toast('个人设置已保存')
  } catch (e) {
    error.value = errorMessage(e)
  } finally {
    saving.value = false
  }
}
</script>

<template>
  <div class="page">
    <header class="page-heading">
      <h1>个人设置</h1>
    </header>
    <form v-if="preferences" class="surface panel" @submit.prevent="save">
      <label>
        外观主题
        <select v-model="theme" :disabled="saving">
          <option value="system">跟随系统</option>
          <option value="dark">深色</option>
          <option value="light">浅色</option>
        </select>
      </label>
      <label>
        默认首选元数据语言
        <select v-model="language" :disabled="saving">
          <option v-for="(label, code) in metadataLanguages" :key="code" :value="code">{{ label }}</option>
        </select>
      </label>
      <label>
        默认第二语言（回退）
        <select v-model="fallback" :disabled="saving">
          <option value="">无（禁用回退）</option>
          <template v-for="(label, code) in metadataLanguages" :key="code">
            <option v-if="code !== language" :value="code">{{ label }}</option>
          </template>
        </select>
      </label>
      <p v-if="error" class="error" role="alert">{{ error }}</p>
      <button type="submit" class="button primary" :disabled="saving">{{ saving ? '正在保存…' : '保存设置' }}</button>
    </form>
  </div>
</template>
