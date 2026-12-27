<script setup lang="ts">
import BaseModal from './BaseModal.vue'
import { computed, ref } from 'vue'
import { api } from '../api'
import { errorMessage } from '../utils/validation'
import FluentIcon from './FluentIcon.vue'
import LibraryCover from './LibraryCover.vue'

const MAX_BYTES = 10 * 1024 * 1024
const ALLOWED_TYPES = new Set(['image/png', 'image/jpeg', 'image/webp'])
const ALLOWED_EXT = /\.(png|jpe?g|webp)$/i

const props = defineProps<{
  library: {
    id: string
    name: string
    cover_url: string | null
    preview_covers: string[]
  }
}>()

const emit = defineEmits<{
  close: []
  updated: [coverUrl: string | null]
}>()

const fileInputRef = ref<HTMLInputElement | null>(null)
const dragOver = ref(false)
const busy = ref(false)
const error = ref('')
const currentCoverUrl = ref<string | null>(props.library.cover_url)
const confirmReset = ref(false)

const sourceLabel = computed(() => {
  if (currentCoverUrl.value) return '自定义封面'
  if (props.library.preview_covers.length > 0) return '自动拼贴默认图'
  return '默认占位'
})

const sourceBadgeClass = computed(() => {
  if (currentCoverUrl.value) return 'badge-admin'
  if (props.library.preview_covers.length > 0) return 'status-active'
  return 'badge-user'
})

function handleClose() {
  if (busy.value) return
  emit('close')
}

function validateFile(file: File): string {
  const typeValid = file.type ? ALLOWED_TYPES.has(file.type) : false
  const extValid = ALLOWED_EXT.test(file.name)
  if (!typeValid && !extValid) {
    return '仅支持 PNG、JPG 或 WebP 格式的图片文件。'
  }
  if (file.size <= 0) {
    return '所选文件为空，请重新选择图片。'
  }
  if (file.size > MAX_BYTES) {
    return '图片体积超过 10 MiB 上限，请压缩后再上传。'
  }
  return ''
}

async function uploadFile(file: File) {
  const validationError = validateFile(file)
  if (validationError) {
    error.value = validationError
    return
  }
  busy.value = true
  error.value = ''
  confirmReset.value = false
  try {
    const response = await api.uploadLibraryCover(props.library.id, file)
    currentCoverUrl.value = response.cover_url
    emit('updated', response.cover_url)
  } catch (e) {
    error.value = errorMessage(e)
  } finally {
    busy.value = false
    if (fileInputRef.value) {
      fileInputRef.value.value = ''
    }
  }
}

function onFileChange(event: Event) {
  const input = event.target as HTMLInputElement
  const file = input.files?.[0]
  if (file) {
    uploadFile(file)
  }
}

function openFilePicker() {
  if (busy.value) return
  fileInputRef.value?.click()
}

function onDragEnter(event: DragEvent) {
  event.preventDefault()
  if (!busy.value) dragOver.value = true
}

function onDragOver(event: DragEvent) {
  event.preventDefault()
  if (!busy.value) dragOver.value = true
}

function onDragLeave(event: DragEvent) {
  event.preventDefault()
  dragOver.value = false
}

function onDrop(event: DragEvent) {
  event.preventDefault()
  dragOver.value = false
  if (busy.value) return
  const file = event.dataTransfer?.files?.[0]
  if (file) {
    uploadFile(file)
  }
}

async function resetCover() {
  if (!currentCoverUrl.value || busy.value) return
  busy.value = true
  error.value = ''
  try {
    await api.deleteLibraryCover(props.library.id)
    currentCoverUrl.value = null
    emit('updated', null)
  } catch (e) {
    error.value = errorMessage(e)
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <BaseModal class="library-image-dialog" :aria-label="`修改封面图 — ${library.name}`" @close="handleClose">
    <div class="dialog-heading">
      <div>
        <h2>修改封面图</h2>
        <p class="muted small">{{ library.name }}</p>
      </div>
      <button
        type="button"
        class="icon-button dialog-close-btn"
        aria-label="关闭弹窗"
        :disabled="busy"
        @click="handleClose"
      >
        <FluentIcon name="close" />
      </button>
    </div>

    <div class="image-dialog-preview">
      <LibraryCover
        :library-id="library.id"
        :name="library.name"
        :cover-url="currentCoverUrl"
        :preview-covers="library.preview_covers"
      />
    </div>

    <div class="image-source-row">
      <span class="muted small">当前来源</span>
      <span :class="['status-badge', sourceBadgeClass]">{{ sourceLabel }}</span>
    </div>

    <div
      class="upload-dropzone"
      :class="{ 'is-dragover': dragOver, 'is-disabled': busy }"
      role="button"
      tabindex="0"
      :aria-disabled="busy"
      aria-label="拖拽图片到此处，或点击选择文件上传"
      @click="openFilePicker"
      @keydown.enter.prevent="openFilePicker"
      @keydown.space.prevent="openFilePicker"
      @dragenter="onDragEnter"
      @dragover="onDragOver"
      @dragleave="onDragLeave"
      @drop="onDrop"
    >
      <input
        ref="fileInputRef"
        type="file"
        class="sr-only"
        accept="image/png,image/jpeg,image/webp,.png,.jpg,.jpeg,.webp"
        :disabled="busy"
        @change="onFileChange"
      >
      <FluentIcon :name="busy ? 'refresh' : 'upload'" :class="{ spinning: busy }" />
      <strong>{{ busy ? '正在处理图片…' : '拖拽图片到此处，或点击选择文件' }}</strong>
      <span class="muted small">支持 PNG / JPG / WebP，上限 10 MiB</span>
    </div>

    <p v-if="error" class="error image-dialog-error" role="alert">{{ error }}</p>

    <div class="actions image-dialog-actions">
      <button
        v-if="currentCoverUrl && !confirmReset"
        type="button"
        class="danger-button"
        :disabled="busy"
        @click="confirmReset = true"
      >
        恢复自动拼贴
      </button>
      <template v-else-if="currentCoverUrl">
        <button type="button" class="danger-button" :disabled="busy" @click="resetCover">
          确认恢复
        </button>
        <button type="button" :disabled="busy" @click="confirmReset = false">取消</button>
      </template>
      <button type="button" class="close-push" :disabled="busy" @click="handleClose">
        关闭
      </button>
    </div>
  </BaseModal>
</template>

<style scoped>
.library-image-dialog {
  width: min(640px, 92vw);
  padding: 28px 32px;
  display: flex;
  flex-direction: column;
  gap: 16px;
}

.image-dialog-preview {
  border-radius: 10px;
  overflow: hidden;
  border: 1px solid var(--stroke-subtle);
}

.image-source-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
}

.upload-dropzone {
  border: 1.5px dashed var(--stroke-elevation);
  border-radius: 10px;
  padding: 26px 18px;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 6px;
  text-align: center;
  cursor: pointer;
  background: var(--layer-default);
  transition: border-color var(--dur-fast) ease, background-color var(--dur-fast) ease;
}

.upload-dropzone .fluent-icon {
  width: 24px;
  height: 24px;
  color: var(--accent);
}

.upload-dropzone.is-dragover, .upload-dropzone:hover:not(.is-disabled) {
  border-color: var(--accent);
  background: var(--accent-subtle);
}

.upload-dropzone.is-disabled {
  opacity: 0.6;
  cursor: not-allowed;
}

.image-dialog-error {
  margin: 0;
  font-size: 13px;
}

.image-dialog-actions {
  display: flex;
  align-items: center;
  gap: 10px;
  margin-top: 2px;
}

@media (max-width: 560px) {
  .library-image-dialog {
    padding: 22px 18px;
  }
}
</style>
