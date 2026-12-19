<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { api, type DirListing } from '../api'
import { errorMessage } from '../state/catalog'

const emit = defineEmits<{ close: []; select: [path: string] }>()

const listing = ref<DirListing | null>(null)
const error = ref('')
const busy = ref(false)

async function load(path = '') {
  busy.value = true
  error.value = ''
  try {
    listing.value = await api.listDirs(path)
  } catch (e) {
    error.value = errorMessage(e)
  } finally {
    busy.value = false
  }
}

onMounted(() => load())
</script>

<template>
  <div class="modal-overlay picker-overlay" @click.self="emit('close')">
    <section class="modal-surface" role="dialog" aria-modal="true" aria-label="选择服务端目录">
      <header class="dialog-heading">
        <h2>选择服务端目录</h2>
        <button type="button" aria-label="关闭" @click="emit('close')">×</button>
      </header>
      <p class="path-text">{{ listing?.current || '选择磁盘或根目录' }}</p>
      <button type="button" :disabled="busy || !listing?.current" @click="load(listing?.parent || '')">
        返回上级
      </button>
      <p v-if="error" class="error">{{ error }}</p>
      <div class="dir-list">
        <button
          v-for="entry in listing?.entries"
          :key="entry.path"
          type="button"
          :disabled="busy || !entry.readable"
          @click="load(entry.path)"
        >
          {{ entry.name }}
          <span v-if="!entry.readable">无读取权限</span>
        </button>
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
    </section>
  </div>
</template>
