<script setup lang="ts">
import { onActivated, ref } from 'vue'
import { api, type PluginInfo, type PluginReport } from '../../api'
import { refreshServiceMeta } from '../../state/meta'
import { toast } from '../../state/toast'
import FluentIcon from '../FluentIcon.vue'
import ConsoleHeading from './ConsoleHeading.vue'

const pluginReport = ref<PluginReport | null>(null)
const pluginError = ref('')
const pluginLoading = ref(false)
const togglingPluginIds = ref<string[]>([])
const pluginSources = { builtin: '内置', external: '外置' }
const pluginCapabilities = { metadata: '元数据', artwork: '艺术图' }

async function loadPlugins(reload = false) {
  if (pluginLoading.value || togglingPluginIds.value.length) return
  pluginLoading.value = true
  pluginError.value = ''
  try {
    if (reload) {
      pluginReport.value = await api.reloadPlugins()
      void refreshServiceMeta()
      toast('插件已重新加载')
    } else {
      const data = await api.getPlugins()
      pluginReport.value = data
    }
  } catch {
    pluginError.value = reload ? '重新加载插件失败，请重试。' : '无法读取插件配置，请重试。'
  } finally {
    pluginLoading.value = false
  }
}

async function setPluginEnabled(plugin: PluginInfo, enabled: boolean) {
  const id = plugin.manifest.id
  if (togglingPluginIds.value.includes(id) || pluginLoading.value) return
  togglingPluginIds.value = [...togglingPluginIds.value, id]
  pluginError.value = ''
  try {
    const data = await api.updatePlugin(id, { enabled })
    plugin.settings = data.settings
    void refreshServiceMeta()
    toast(enabled ? '插件已启用' : '插件已停用')
  } catch {
    pluginError.value = `无法更新插件「${plugin.manifest.name}」的启停状态，请重试。`
  } finally {
    togglingPluginIds.value = togglingPluginIds.value.filter(item => item !== id)
  }
}

function togglePlugin(plugin: PluginInfo, event: Event) {
  const control = event.target as HTMLInputElement
  control.checked = plugin.settings.enabled
  void setPluginEnabled(plugin, !plugin.settings.enabled)
}

onActivated(() => {
  if (!pluginReport.value) void loadPlugins()
})
</script>

<template>
  <ConsoleHeading title="插件">
    <RouterLink
      class="button"
      :to="{ path: '/console', query: { tab: 'settings' } }"
    >
      <FluentIcon name="settings" /> 网络设置
    </RouterLink>
    <button
      type="button"
      :disabled="!pluginReport || pluginLoading || togglingPluginIds.length > 0"
      @click="loadPlugins(true)"
    >
      <FluentIcon name="refresh" :class="{ spinning: pluginLoading }" />
      {{ pluginLoading ? '正在加载…' : '重新加载插件' }}
    </button>
  </ConsoleHeading>

  <p v-if="pluginError" class="notice error plugin-notice" role="alert">
    {{ pluginError }}
    <button v-if="!pluginReport" type="button" @click="loadPlugins()">重试</button>
  </p>
  <p v-if="pluginLoading && !pluginReport" class="muted" role="status">正在加载插件…</p>

  <section v-if="pluginReport" class="plugin-list-section" aria-label="插件列表">
    <div v-if="pluginReport.errors.length" class="notice error plugin-notice" role="alert">
      <strong><FluentIcon name="alert" /> {{ pluginReport.errors.length }} 个插件加载异常</strong>
      <ul>
        <li v-for="(issue, index) in pluginReport.errors" :key="index">
          {{ issue.id }}（{{ pluginSources[issue.source] }}） · {{ issue.message }}
        </li>
      </ul>
    </div>
    <p v-if="!pluginReport.plugins.length" class="muted">暂无可用插件。</p>
    <div v-else class="plugin-card-grid">
      <article
        v-for="plugin in pluginReport.plugins"
        :key="plugin.manifest.id"
        class="panel surface plugin-card"
      >
        <div class="plugin-card-head">
          <div>
            <h2 class="plugin-card-title">
              {{ plugin.manifest.name }}
              <span class="muted small">v{{ plugin.manifest.version }}</span>
            </h2>
            <div class="actions plugin-card-tags">
              <span class="chip">{{ pluginSources[plugin.source] }}</span>
              <span
                v-for="capability in plugin.manifest.capabilities"
                :key="capability"
                class="chip"
              >
                {{ pluginCapabilities[capability] }}
              </span>
            </div>
          </div>
          <label class="scrape-check plugin-card-switch">
            <input
              type="checkbox"
              role="switch"
              :checked="plugin.settings.enabled"
              :disabled="togglingPluginIds.includes(plugin.manifest.id) || pluginLoading"
              @change="togglePlugin(plugin, $event)"
            >
            <span>{{ plugin.settings.enabled ? '已启用' : '已停用' }}</span>
          </label>
        </div>
        <p v-if="plugin.manifest.description" class="muted small plugin-card-desc">
          {{ plugin.manifest.description }}
        </p>
        <div class="actions plugin-card-footer">
          <RouterLink
            class="button"
            :to="`/console/plugins/${encodeURIComponent(plugin.manifest.id)}`"
          >
            <FluentIcon name="settings" /> 设置
          </RouterLink>
        </div>
      </article>
    </div>
  </section>
</template>

<style scoped>
.plugin-list-section { display: grid; gap: 12px; }
.plugin-notice {
  margin-bottom: 16px;
}
.plugin-card-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(300px, 1fr));
  gap: 16px;
}
.plugin-card {
  display: flex;
  flex-direction: column;
  gap: 12px;
  border-radius: 12px;
  overflow-wrap: anywhere;
}
.plugin-card-head {
  display: flex;
  justify-content: space-between;
  align-items: start;
  gap: 12px;
}
.plugin-card-title {
  margin: 0;
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 8px;
}
.plugin-card-tags {
  margin-top: 8px;
  gap: 6px;
}
.plugin-card-switch {
  flex: none;
  margin: 0;
  cursor: pointer;
}
.plugin-card-desc {
  margin: 0;
  line-height: 1.5;
}
.plugin-card-footer {
  margin-top: auto;
  justify-content: flex-end;
}
.scrape-check {
  display: flex;
  align-items: center;
  gap: 8px;
}
.scrape-check input {
  width: auto;
  margin: 0;
}
</style>
