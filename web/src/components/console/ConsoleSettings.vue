<script setup lang="ts">
import { computed, onActivated, ref } from 'vue'
import { api, type SystemSettings } from '../../api'
import { toast } from '../../state/toast'
import { metadataLanguages, metadataLanguageName } from '../../utils/language'
import { errorMessage } from '../../utils/validation'
import ConsoleHeading from './ConsoleHeading.vue'
import ConsoleNetworkSettings from './ConsoleNetworkSettings.vue'

const error = ref('')
const settings = ref<SystemSettings | null>(null)
const settingsBusy = ref(false)

const languageOptions = computed(() => {
  const options = { ...metadataLanguages.value }
  for (const code of [settings.value?.metadata_language, settings.value?.metadata_fallback_language]) {
    if (code && !Object.hasOwn(options, code)) options[code] = metadataLanguageName(code)
  }
  return options
})

async function loadSettings() {
  if (settingsBusy.value) return
  error.value = ''
  settings.value = null
  settingsBusy.value = true
  try {
    settings.value = await api.getSystemSettings()
  } catch (e) {
    error.value = errorMessage(e)
  } finally {
    settingsBusy.value = false
  }
}

function resetDuplicateFallback() {
  const current = settings.value
  if (current && current.metadata_language === current.metadata_fallback_language) {
    current.metadata_fallback_language = ''
  }
}

async function saveSettings() {
  if (!settings.value || settingsBusy.value) return
  settingsBusy.value = true
  error.value = ''
  try {
    settings.value = await api.updateSystemSettings(settings.value)
    toast('系统设置已保存')
  } catch (e) {
    error.value = errorMessage(e)
  } finally {
    settingsBusy.value = false
  }
}

onActivated(loadSettings)
</script>

<template>
  <ConsoleHeading title="系统设置" />

  <div class="settings-sections">
    <section class="settings-group" aria-labelledby="settings-language-heading">
      <header class="settings-group-head">
        <h2 id="settings-language-heading">元数据默认语言</h2>
        <p class="muted small">各游戏库未单独指定语言时，将默认继承以下刮削语言顺序。</p>
      </header>

      <form v-if="settings" class="surface settings-card" @submit.prevent="saveSettings">
        <div class="setting-row">
          <div class="setting-row-copy">
            <label for="sys-meta-lang">默认首选元数据语言</label>
            <p class="muted small">刮削游戏标题、简介与元数据时的优先语言。</p>
          </div>
          <div class="setting-row-control">
            <select
              id="sys-meta-lang"
              v-model="settings.metadata_language"
              class="setting-select"
              :disabled="settingsBusy"
              @change="resetDuplicateFallback"
            >
              <option v-for="(label, code) in languageOptions" :key="code" :value="code">{{ label }}</option>
            </select>
          </div>
        </div>

        <div class="setting-row">
          <div class="setting-row-copy">
            <label for="sys-meta-fallback">默认第二语言（回退）</label>
            <p class="muted small">首选语言缺失字段时的自动补全语言。</p>
          </div>
          <div class="setting-row-control">
            <select
              id="sys-meta-fallback"
              v-model="settings.metadata_fallback_language"
              class="setting-select"
              :disabled="settingsBusy"
            >
              <option value="">无</option>
              <option
                v-for="(label, code) in languageOptions"
                :key="code"
                :value="code"
                :disabled="code === settings.metadata_language"
              >{{ label }}</option>
            </select>
          </div>
        </div>

        <footer class="settings-card-footer">
          <span></span>
          <button type="submit" class="primary" :disabled="settingsBusy">保存设置</button>
        </footer>
      </form>
      <p v-else-if="settingsBusy" class="surface settings-card-state muted small" role="status">正在加载系统设置…</p>
    </section>
    <ConsoleNetworkSettings />
  </div>

  <p v-if="error" class="error console-error" role="alert">{{ error }}</p>
</template>

<style scoped src="./settings.css"></style>
