<script setup lang="ts">
import { onActivated, ref } from 'vue'
import { api, type PluginNetworkSettings } from '../../api'
import { toast } from '../../state/toast'

const network = ref<PluginNetworkSettings | null>(null)
const networkLoading = ref(false)
const proxyInput = ref('')
const showProxy = ref(true)
const clearProxy = ref(false)
const timeout = ref<number | string>(15)
const networkBusy = ref(false)
const networkError = ref('')

function setNetwork(settings: PluginNetworkSettings) {
  network.value = settings
  proxyInput.value = ''
  clearProxy.value = false
  timeout.value = settings.request_timeout_secs
}

async function loadNetwork() {
  if (network.value || networkLoading.value) return
  networkLoading.value = true
  networkError.value = ''
  try {
    const data = await api.getPlugins()
    setNetwork(data.network)
  } catch {
    networkError.value = '无法读取网络配置，请重试。'
  } finally {
    networkLoading.value = false
  }
}

async function saveNetwork() {
  if (!network.value || networkBusy.value) return
  networkError.value = ''
  const proxy = clearProxy.value ? '' : proxyInput.value.trim() || undefined
  const seconds = Number(timeout.value)
  if (!Number.isInteger(seconds) || seconds < 3 || seconds > 60) {
    networkError.value = '请求超时必须为 3～60 秒之间的整数。'
    return
  }
  if (proxy) {
    const url = URL.canParse(proxy) ? new URL(proxy) : null
    if (!url?.hostname || !/^(https?|socks5h?):$/.test(url.protocol)) {
      networkError.value = '请输入有效的 HTTP、HTTPS 或 SOCKS5 代理地址。'
      return
    }
  }
  networkBusy.value = true
  try {
    const data = await api.updatePluginSettings({ proxy_url: proxy, request_timeout_secs: seconds })
    setNetwork(data.network)
    toast('网络配置已保存')
  } catch {
    networkError.value = '无法保存网络配置，请检查代理地址和超时设置。'
  } finally {
    networkBusy.value = false
  }
}

onActivated(loadNetwork)
</script>

<template>
  <section class="settings-group" aria-label="通用网络设置">
    <header class="settings-group-head">
      <h2>通用网络设置</h2>
      <p class="muted small">应用于所有需要发起外部请求的刮削插件。</p>
    </header>

    <form v-if="network" class="surface settings-card" @submit.prevent="saveNetwork">
      <div class="setting-row">
        <div class="setting-row-copy">
          <label for="sys-net-proxy">代理地址（可选）</label>
          <p v-if="network.proxy_url" class="muted small">
            当前地址 {{ network.proxy_url }}。留空保存将保持当前代理不变；输入新地址可替换，或勾选清空代理。
          </p>
          <p v-else class="muted small">支持 HTTP、HTTPS 或 SOCKS5 代理；留空则直连。</p>
        </div>
        <div class="setting-row-control setting-row-control-stack">
          <div class="proxy-input-row">
            <input
              id="sys-net-proxy"
              v-model="proxyInput"
              class="setting-input-wide"
              :type="showProxy ? 'text' : 'password'"
              autocomplete="off"
              spellcheck="false"
              :disabled="networkBusy || clearProxy"
              placeholder="HTTP、HTTPS 或 SOCKS5"
            >
            <button type="button" :disabled="networkBusy || clearProxy" @click="showProxy = !showProxy">
              {{ showProxy ? '隐藏代理地址' : '显示代理地址' }}
            </button>
          </div>
          <label v-if="network.proxy_url" class="setting-inline-check">
            <input v-model="clearProxy" type="checkbox" :disabled="networkBusy">
            <span>清空代理</span>
          </label>
        </div>
      </div>

      <div class="setting-row">
        <div class="setting-row-copy">
          <label for="sys-net-timeout">请求超时（秒）</label>
          <p class="muted small">单次外部请求的超时上限（3～60 秒）。</p>
        </div>
        <div class="setting-row-control">
          <div class="setting-number-wrap">
            <input
              id="sys-net-timeout"
              v-model.number="timeout"
              class="setting-input-number"
              type="number"
              required
              min="3"
              max="60"
              step="1"
              :disabled="networkBusy"
            >
            <span class="muted small">秒</span>
          </div>
        </div>
      </div>

      <footer class="settings-card-footer">
        <span v-if="networkError" class="error small" role="alert">{{ networkError }}</span>
        <span v-else></span>
        <button type="submit" class="primary" :disabled="networkBusy">
          {{ networkBusy ? '正在保存…' : '保存网络配置' }}
        </button>
      </footer>
    </form>
    <p v-else-if="networkLoading" class="surface settings-card-state muted small" role="status">正在加载网络设置…</p>
    <div v-else-if="networkError" class="surface settings-card-state error small" role="alert">
      <span>{{ networkError }}</span>
      <button type="button" @click="loadNetwork">重试</button>
    </div>
  </section>
</template>

<style scoped src="./settings.css"></style>

<style scoped>
.proxy-input-row {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
}
.proxy-input-row input { min-width: 0; }
.proxy-input-row button { flex: none; }
</style>
