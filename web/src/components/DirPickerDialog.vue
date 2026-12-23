<script setup lang="ts">
import BaseModal from './BaseModal.vue'
import { onMounted, ref } from 'vue'
import { api, type DirListing } from '../api'
import { errorMessage } from '../utils/validation'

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
  <BaseModal aria-label="选择服务端目录" @close="emit('close')">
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
  </BaseModal>
</template>

<style scoped>
.path-text { overflow-wrap: anywhere; line-height: 1.6; }
.dir-list { display: grid; gap: 4px; max-height: 40vh; overflow: auto; margin: 14px 0; }
.dir-list button { justify-content: space-between; text-align: left; }
</style>
