<script setup lang="ts">
import BaseModal from './BaseModal.vue'
import FluentIcon from './FluentIcon.vue'
import { computed, onMounted, ref } from 'vue'
import { api, type DirListing } from '../api'
import { errorMessage } from '../utils/validation'

const props = defineProps<{ initialPath?: string }>()
const emit = defineEmits<{ close: []; select: [path: string] }>()

const listing = ref<DirListing | null>(null)
const error = ref('')
const busy = ref(false)
const filter = ref('')
const breadcrumbs = computed(() => pathSegments(listing.value?.current ?? ''))
const visibleEntries = computed(() => {
  const query = filter.value.trim().toLowerCase()
  return listing.value?.entries.filter(entry => entry.name.toLowerCase().includes(query)) ?? []
})

function pathSegments(path: string) {
  const normalized = /^(?:[a-z]:[\\/]|\\\\)/i.test(path) ? path.replace(/\\/g, '/') : path
  const root = normalized.match(/^(?:\/\/[^/]+\/[^/]+\/?|[a-z]:\/|\/)/i)?.[0] ?? ''
  const segments = root ? [{ name: root, path: root }] : []
  let current = root
  for (const name of normalized.slice(root.length).split('/').filter(Boolean)) {
    current += current && !current.endsWith('/') ? `/${name}` : name
    segments.push({ name, path: current })
  }
  return segments
}

async function load(path = '') {
  busy.value = true
  error.value = ''
  try {
    listing.value = await api.listDirs(path)
    filter.value = ''
    return true
  } catch (e) {
    error.value = errorMessage(e)
    return false
  } finally {
    busy.value = false
  }
}

onMounted(async () => {
  const path = props.initialPath?.trim()
  if (!path) {
    await load()
  } else if (!await load(path)) {
    const parent = pathSegments(path).at(-2)
    if (parent) await load(parent.path)
  }
})
</script>

<template>
  <BaseModal aria-label="选择服务端目录" @close="emit('close')">
    <header class="dialog-heading">
      <h2>选择服务端目录</h2>
      <button type="button" class="icon-button" aria-label="关闭" @click="emit('close')">
        <FluentIcon name="close" />
      </button>
    </header>
    <nav class="path-bar" aria-label="当前目录路径">
      <button type="button" class="text-button" :disabled="busy" @click="load()">磁盘或根目录</button>
      <template v-for="(segment, index) in breadcrumbs" :key="segment.path">
        <span aria-hidden="true">›</span>
        <button type="button" class="text-button" :disabled="busy"
          :aria-current="index === breadcrumbs.length - 1 ? 'location' : undefined" @click="load(segment.path)"
        >{{ segment.name }}</button>
      </template>
    </nav>
    <button type="button" :disabled="busy || !listing?.current" @click="load(listing?.parent || '')">
      返回上级
    </button>
    <label>
      筛选子目录
      <input v-model="filter" type="search" placeholder="输入目录名称">
    </label>
    <p v-if="error" class="error">{{ error }}</p>
    <div class="dir-list">
      <div v-for="entry in visibleEntries" :key="entry.path" class="dir-row">
        <button type="button" class="dir-name" :disabled="busy || !entry.readable" @click="load(entry.path)">
          {{ entry.name }}
          <span v-if="!entry.readable">无读取权限</span>
        </button>
        <button v-if="entry.readable" type="button" :disabled="busy" :aria-label="`选定 ${entry.name}`"
          @click="emit('select', entry.path)"
        >选定</button>
      </div>
      <p v-if="filter.trim() && !visibleEntries.length" class="muted" role="status">没有匹配的子目录。</p>
    </div>
    <div class="actions end">
      <button type="button" @click="emit('close')">取消</button>
      <button
        type="button"
        class="primary"
        :disabled="!listing?.current || busy"
        @click="listing?.current && emit('select', listing.current)"
      >
        选择当前目录
      </button>
    </div>
  </BaseModal>
</template>

<style scoped>
.path-bar { display: flex; align-items: center; flex-wrap: wrap; gap: 4px; margin: 12px 0; }
.path-bar button { max-width: 100%; text-align: left; overflow-wrap: anywhere; }
.dir-list { display: grid; gap: 4px; max-height: 40vh; overflow: auto; margin: 14px 0; }
.dir-row { display: grid; grid-template-columns: minmax(0, 1fr) auto; gap: 8px; }
.dir-name { justify-content: space-between; text-align: left; overflow-wrap: anywhere; }
</style>
