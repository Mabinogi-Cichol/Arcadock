<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useRoute } from 'vue-router'
import { api, type PluginInfo, type PluginSettingValue, type PluginTestResult } from '../api'
import { refreshServiceMeta } from '../state/meta'
import { toast } from '../state/toast'
import FluentIcon from '../components/FluentIcon.vue'

const route = useRoute()

const pluginSources = { builtin: '内置', external: '外置' }
const pluginCapabilities = { metadata: '元数据', artwork: '艺术图' }
const pluginsListRoute = { path: '/console', query: { tab: 'plugins' } }

const pluginId = computed(() => {
  const raw = route.params.id
  if (typeof raw !== 'string') return ''
  try {
    return decodeURIComponent(raw)
  } catch {
    return raw
  }
})

const loading = ref(false)
const loadError = ref('')
const notFound = ref(false)
const plugin = ref<PluginInfo | null>(null)

const values = ref<Record<string, PluginSettingValue>>({})
const clearKeys = ref<string[]>([])
const busy = ref(false)
const actionError = ref('')
const testResult = ref<PluginTestResult | null>(null)

function resetDraft(target: PluginInfo) {
  values.value = Object.fromEntries(target.manifest.settings.map(field => {
    const value = target.settings.values[field.key]
    if (field.type === 'secret') return [field.key, '']
    return [field.key, typeof value === 'object' ? '' : value ?? (field.type === 'boolean' ? false : '')]
  }))
  clearKeys.value = []
  actionError.value = ''
  testResult.value = null
}

function secretConfigured(key: string) {
  if (!plugin.value) return false
  const value = plugin.value.settings.values[key]
  return typeof value === 'object' && value.has_value
}

const hasMissingRequiredCredentials = computed(() => plugin.value?.manifest.settings.some(field => {
  if (!field.required) return false
  if (field.type === 'secret') return !secretConfigured(field.key) && !values.value[field.key]
  return field.type === 'string' && String(values.value[field.key] ?? '').trim() === ''
}) ?? false)

async function loadPlugin() {
  if (!pluginId.value) {
    plugin.value = null
    notFound.value = true
    loadError.value = ''
    return
  }
  loading.value = true
  loadError.value = ''
  notFound.value = false
  try {
    const data = await api.getPlugins()
    const found = data.plugins.find(item => item.manifest.id === pluginId.value) ?? null
    plugin.value = found
    if (found) {
      resetDraft(found)
    } else {
      notFound.value = true
    }
  } catch {
    plugin.value = null
    loadError.value = '无法读取插件详情，请重试。'
  } finally {
    loading.value = false
  }
}

watch(pluginId, () => {
  void loadPlugin()
}, { immediate: true })

const payloadValues = computed(() => {
  const target = plugin.value
  if (!target) return {}
  return Object.fromEntries(target.manifest.settings.flatMap(field => {
    const value = values.value[field.key]
    if (field.type !== 'secret') {
      const current = target.settings.values[field.key]
      return value === current || (current === undefined && (value === '' || value === false))
        ? [] : [[field.key, value]]
    }
    if (clearKeys.value.includes(field.key)) return [[field.key, '']]
    return value === '' ? [] : [[field.key, value]]
  }))
})
const isDirty = computed(() => Object.keys(payloadValues.value).length > 0)

async function savePlugin(enabled?: boolean) {
  const target = plugin.value
  if (!target || busy.value || loading.value) return false
  busy.value = true
  actionError.value = ''
  try {
    const data = await api.updatePlugin(
      target.manifest.id,
      enabled === undefined ? { values: payloadValues.value } : { enabled }
    )
    target.settings = data.settings
    if (enabled !== undefined) void refreshServiceMeta()
    if (enabled === undefined) {
      for (const field of target.manifest.settings) {
        if (field.type === 'secret') values.value[field.key] = ''
      }
      clearKeys.value = []
    }
    testResult.value = null
    toast(enabled === undefined ? '插件配置已保存' : enabled ? '插件已启用' : '插件已停用')
    return true
  } catch {
    actionError.value = '无法保存插件配置，请检查参数后重试。'
    return false
  } finally {
    busy.value = false
  }
}

function toggleEnabled(event: Event) {
  if (!plugin.value) return
  const control = event.target as HTMLInputElement
  control.checked = plugin.value.settings.enabled
  void savePlugin(!plugin.value.settings.enabled)
}

function markSecretClear(key: string) {
  values.value[key] = ''
  if (!clearKeys.value.includes(key)) clearKeys.value.push(key)
}

function undoSecretClear(key: string) {
  clearKeys.value = clearKeys.value.filter(item => item !== key)
}

async function runTest() {
  const target = plugin.value
  if (!target || busy.value || loading.value) return
  testResult.value = null
  if (isDirty.value && !await savePlugin()) return
  if (pluginId.value !== target.manifest.id || plugin.value !== target) return
  busy.value = true
  actionError.value = ''
  try {
    testResult.value = await api.testPlugin(target.manifest.id)
  } catch {
    actionError.value = '无法执行连接测试，请重试。'
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <div class="page console-page plugin-detail-page">
    <div class="plugin-detail-back">
      <RouterLink class="text-button plugin-back-link" :to="pluginsListRoute">
        <FluentIcon name="back" /> 返回插件列表
      </RouterLink>
    </div>

    <p v-if="loading && !plugin" class="muted" role="status">正在加载插件设置…</p>

    <div v-else-if="loadError" class="notice error plugin-detail-notice" role="alert">
      <span>{{ loadError }}</span>
      <button type="button" @click="loadPlugin">重试</button>
    </div>

    <section v-else-if="notFound || !plugin" class="surface panel plugin-detail-empty">
      <h1>未找到该插件</h1>
      <p class="muted">插件「{{ pluginId || '未知' }}」不存在或未能成功加载。</p>
      <div class="actions">
        <RouterLink class="button primary" :to="pluginsListRoute">返回插件列表</RouterLink>
      </div>
    </section>

    <template v-else>
      <header class="page-heading console-heading">
        <div class="plugin-detail-heading">
          <div class="plugin-detail-title-row">
            <h1>{{ plugin.manifest.name }}</h1>
            <span class="muted small">v{{ plugin.manifest.version }}</span>
          </div>
          <div class="actions plugin-detail-tags">
            <span class="chip">{{ pluginSources[plugin.source] }}</span>
            <span v-for="capability in plugin.manifest.capabilities" :key="capability" class="chip">
              {{ pluginCapabilities[capability] }}
            </span>
          </div>
        </div>

        <div class="console-heading-actions plugin-detail-actions">
          <label class="plugin-switch">
            <input
              type="checkbox"
              role="switch"
              :checked="plugin.settings.enabled"
              :disabled="busy || loading"
              @change="toggleEnabled"
            >
            <span>{{ plugin.settings.enabled ? '已启用' : '已停用' }}</span>
          </label>
          <button type="button" :disabled="busy || loading" @click="runTest">
            <FluentIcon name="check-circle" /> {{ isDirty ? '保存并测试连接' : '测试连接' }}
          </button>
        </div>
      </header>

      <p v-if="testResult" class="notice small plugin-detail-notice" :class="testResult.ok ? 'success' : 'error'" role="status">
        {{ testResult.ok ? '连接成功' : '测试失败' }} · {{ testResult.message }} · {{ testResult.duration_ms }} 毫秒
      </p>
      <p v-if="actionError" class="notice error small plugin-detail-notice" role="alert">{{ actionError }}</p>

      <section class="surface panel plugin-detail-card">
        <h2>基础信息</h2>
        <p v-if="plugin.manifest.description" class="plugin-detail-desc">{{ plugin.manifest.description }}</p>
        <p v-else class="muted small">暂无插件描述。</p>
        <dl class="plugin-meta-list small">
          <div>
            <dt class="muted">插件 ID</dt>
            <dd><code>{{ plugin.manifest.id }}</code></dd>
          </div>
          <div v-if="plugin.manifest.author">
            <dt class="muted">作者</dt>
            <dd>{{ plugin.manifest.author }}</dd>
          </div>
          <div v-if="plugin.manifest.allowed_hosts.length">
            <dt class="muted">允许访问域名</dt>
            <dd class="plugin-hosts">
              <code v-for="host in plugin.manifest.allowed_hosts" :key="host">{{ host }}</code>
            </dd>
          </div>
        </dl>
      </section>

      <section class="surface panel plugin-detail-card">
        <h2>参数设置</h2>
        <p v-if="hasMissingRequiredCredentials" class="notice small" role="status">
          请先补齐必填 API 凭据，再点击「保存并测试连接」验证配置。
        </p>
        <p v-if="!plugin.manifest.settings.length" class="muted">该插件无需额外参数配置。</p>
        <form v-else class="plugin-settings-form" @submit.prevent="savePlugin()">
          <div v-for="field in plugin.manifest.settings" :key="field.key" class="plugin-field">
            <label v-if="field.type === 'boolean'" class="plugin-switch">
              <input v-model="values[field.key]" type="checkbox" :disabled="busy || loading">
              <span>{{ field.label }}</span>
              <span v-if="field.required" class="chip plugin-field-chip">必填</span>
            </label>
            <label v-else-if="field.type === 'select'">
              {{ field.label }}
              <span v-if="field.required" class="chip plugin-field-chip">必填</span>
              <select v-model="values[field.key]" :disabled="busy || loading">
                <option disabled value="">请选择</option>
                <option v-for="option in field.options" :key="option.value" :value="option.value">{{ option.label }}</option>
              </select>
            </label>
            <div v-else-if="field.type === 'secret'" class="plugin-secret-row">
              <label>
                {{ field.label }}
                <span class="chip plugin-field-chip">{{ field.required ? '必填' : '可选' }}</span>
                <input
                  v-model="values[field.key]"
                  type="password"
                  autocomplete="new-password"
                  :disabled="busy || loading || clearKeys.includes(field.key)"
                  :placeholder="clearKeys.includes(field.key) ? '保存时清空' : secretConfigured(field.key) ? '已配置' : '未配置'"
                >
              </label>
              <button
                v-if="clearKeys.includes(field.key)"
                type="button"
                :disabled="busy || loading"
                @click="undoSecretClear(field.key)"
              >
                撤销清空
              </button>
              <button
                v-else-if="secretConfigured(field.key)"
                type="button"
                :disabled="busy || loading"
                @click="markSecretClear(field.key)"
              >
                清空
              </button>
            </div>
            <label v-else>
              {{ field.label }}
              <span v-if="field.required" class="chip plugin-field-chip">必填</span>
              <input v-model="values[field.key]" type="text" :disabled="busy || loading">
            </label>
            <p v-if="field.description" class="muted small plugin-field-desc">{{ field.description }}</p>
            <p v-if="field.help_url?.startsWith('https://')" class="small plugin-field-desc">
              <a class="plugin-help-link" :href="field.help_url" target="_blank" rel="noopener noreferrer">{{ field.help_label || '获取 API 凭据' }} ↗</a>
            </p>
          </div>
          <div class="actions">
            <button type="submit" class="primary" :disabled="busy || loading">
              {{ busy ? '正在保存…' : '保存配置' }}
            </button>
          </div>
        </form>
      </section>
    </template>
  </div>
</template>

<style scoped>
.plugin-detail-back {
  margin-bottom: 12px;
}
.plugin-back-link {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding-inline: 0;
}
.plugin-detail-heading {
  display: grid;
  gap: 10px;
}
.plugin-detail-title-row {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 10px;
}
.plugin-detail-tags {
  gap: 6px;
}
.plugin-detail-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 12px;
}
.plugin-detail-notice {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  margin-bottom: 16px;
}
.plugin-detail-card {
  display: grid;
  gap: 14px;
  margin-bottom: 16px;
  border-radius: 12px;
  overflow-wrap: anywhere;
}
.plugin-detail-card h2,
.plugin-detail-card p,
.plugin-detail-card label {
  margin: 0;
}
.plugin-detail-desc {
  line-height: 1.6;
}
.plugin-meta-list {
  display: grid;
  gap: 10px;
  margin: 0;
}
.plugin-meta-list > div {
  display: grid;
  gap: 4px;
}
.plugin-meta-list dd {
  margin: 0;
}
.plugin-hosts {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
.plugin-hosts code {
  padding: 2px 6px;
  border-radius: 6px;
  background: var(--bg);
  border: 1px solid var(--stroke-subtle);
}
.plugin-settings-form {
  display: grid;
  gap: 16px;
  max-width: 660px;
}
.plugin-field {
  display: grid;
  gap: 6px;
}
.plugin-field-desc {
  line-height: 1.5;
}
.plugin-field-chip {
  margin-inline-start: 4px;
}
.plugin-help-link {
  color: var(--accent);
  text-decoration: underline;
  text-underline-offset: 2px;
}
.plugin-help-link:hover {
  opacity: 0.85;
}
.plugin-switch {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  margin: 0;
  cursor: pointer;
}
.plugin-switch input {
  width: auto;
  margin: 0;
}
.plugin-secret-row {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  align-items: end;
  gap: 8px;
}
.plugin-detail-empty {
  display: grid;
  gap: 14px;
}
.plugin-detail-empty h1,
.plugin-detail-empty p {
  margin: 0;
}
</style>
