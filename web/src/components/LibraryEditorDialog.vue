<script setup lang="ts">
import { ref } from 'vue'
import { api, type AdminLibrary, type AdminLibraryPath } from '../api'
import { errorMessage } from '../state/catalog'
import DirPickerDialog from './DirPickerDialog.vue'
import FluentIcon from './FluentIcon.vue'

const props = defineProps<{ library: AdminLibrary | null }>()
const emit = defineEmits<{
  close: []
  saved: []
  'edit-image': []
}>()

const name = ref(props.library?.name || '')
const paths = ref(props.library?.paths.map(p => p.raw) || [''])
const picker = ref<number | null>(null)
const busy = ref(false)
const error = ref('')

function pathStatus(raw: string): AdminLibraryPath | null {
  if (!props.library) return null
  const trimmed = raw.trim()
  if (!trimmed) return null
  return props.library.paths.find(p => p.raw === trimmed) || null
}

function isPathOnline(info: AdminLibraryPath) {
  return info.exists && info.is_dir && info.readable
}

async function save() {
  if (
    !name.value.trim() ||
    !paths.value.length ||
    paths.value.some(p => !p.trim())
  ) {
    error.value = '请填写游戏库名称和至少一条有效目录路径。'
    return
  }
  busy.value = true
  error.value = ''
  try {
    const payload = {
      name: name.value.trim(),
      paths: paths.value.map(p => p.trim()),
    }
    if (props.library) {
      await api.updateLibrary(props.library.id, payload)
    } else {
      await api.createLibrary(payload)
    }
    emit('saved')
  } catch (e) {
    error.value = errorMessage(e)
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <div class="modal-overlay">
    <section
      v-show="picker === null"
      class="modal-surface library-editor-dialog"
      role="dialog"
      aria-modal="true"
      :aria-label="library ? '编辑游戏库' : '新建游戏库'"
    >
      <div class="dialog-heading">
        <div>
          <h2>{{ library ? '管理设置与目录' : '新建游戏库' }}</h2>
          <p v-if="library" class="muted small">{{ library.name }}</p>
        </div>
        <button
          type="button"
          class="icon-button dialog-close-btn"
          aria-label="关闭弹窗"
          :disabled="busy"
          @click="emit('close')"
        >
          <FluentIcon name="close" />
        </button>
      </div>

      <form class="editor-form" @submit.prevent="save">
        <section class="editor-section">
          <h3 class="editor-section-title">基础信息</h3>
          <label>
            名称
            <input v-model="name" :disabled="busy" required placeholder="例如：独立游戏">
          </label>
        </section>

        <section class="editor-section">
          <h3 class="editor-section-title">目录源</h3>
          <p class="muted small section-hint">
            游戏库源目录保持只读访问，服务端不会向源目录写入任何文件。
          </p>

          <div
            v-for="(value, index) in paths"
            :key="index"
            class="editor-path-item"
          >
            <div class="path-row">
              <input v-model="paths[index]" :disabled="busy" aria-label="目录路径" required placeholder="/games/indie">
              <button
                type="button"
                class="path-browse-btn"
                :disabled="busy"
                @click="picker = index"
              >
                <FluentIcon name="folder" />
                <span>浏览目录</span>
              </button>
              <button
                type="button"
                class="icon-button path-remove-btn"
                :disabled="busy || paths.length === 1"
                aria-label="移除该目录"
                title="移除该目录"
                @click="paths.splice(index, 1)"
              >
                <FluentIcon name="trash" />
              </button>
            </div>
            <div v-if="pathStatus(value)" class="editor-path-status">
              <span
                class="status-dot"
                :class="isPathOnline(pathStatus(value)!) ? 'is-online' : 'is-offline'"
              ></span>
              <span
                class="small"
                :class="isPathOnline(pathStatus(value)!) ? 'success' : 'error'"
              >
                {{ isPathOnline(pathStatus(value)!) ? '在线' : '离线' }}
              </span>
              <span class="muted small editor-path-resolved">{{ pathStatus(value)!.resolved }}</span>
            </div>
          </div>

          <button type="button" class="add-path-btn" :disabled="busy" @click="paths.push('')">
            <FluentIcon name="plus" /> 添加目录
          </button>
        </section>

        <p v-if="busy" class="notice editor-busy-notice" role="status">
          <FluentIcon name="refresh" class="spinning" />
          <span>正在保存配置…</span>
        </p>

        <p v-if="error" class="error">{{ error }}</p>

        <div class="actions editor-actions">
          <button
            v-if="library"
            type="button"
            class="editor-image-btn"
            :disabled="busy"
            @click="emit('edit-image')"
          >
            <FluentIcon name="image" /> 修改封面图
          </button>
          <div class="actions end close-push">
            <button type="button" :disabled="busy" @click="emit('close')">取消</button>
            <button class="primary" :disabled="busy">
              <FluentIcon v-if="busy" name="refresh" class="spinning" />
              <span>{{ busy ? '正在保存…' : '保存' }}</span>
            </button>
          </div>
        </div>
      </form>
    </section>

    <DirPickerDialog
      v-if="picker !== null"
      @close="picker = null"
      @select="path => { if (picker !== null) paths[picker] = path; picker = null }"
    />
  </div>
</template>
