<script setup lang="ts">
import { ref } from 'vue'
import { api, type AdminLibrary } from '../api'
import { catalog, errorMessage } from '../state/catalog'
import DirPickerDialog from './DirPickerDialog.vue'
const props = defineProps<{ library: AdminLibrary | null }>()
const emit = defineEmits<{ close: []; saved: [] }>()
const id = ref(props.library?.id || ''), name = ref(props.library?.name || ''), paths = ref(props.library?.paths.map(p => p.raw) || [''])
const picker = ref<number | null>(null), busy = ref(false), error = ref('')
async function save() {
  if (!/^[a-z0-9][a-z0-9_-]*$/.test(id.value) || !name.value.trim() || !paths.value.length || paths.value.some(p => !p.trim())) { error.value = '请填写有效的 ID、名称和至少一条目录路径。'; return }
  busy.value = true; error.value = ''
  try {
    const payload = { name: name.value.trim(), paths: paths.value.map(p => p.trim()) }
    if (props.library) await api.updateLibrary(id.value, catalog.adminToken, payload)
    else await api.createLibrary(catalog.adminToken, { id: id.value, ...payload })
    emit('saved')
  } catch (e) { error.value = errorMessage(e) } finally { busy.value = false }
}
</script>
<template>
  <div class="modal-overlay" @click.self="emit('close')">
    <section v-show="picker === null" class="modal-surface" role="dialog" aria-modal="true" :aria-label="library ? '编辑游戏库' : '新建游戏库'">
      <h2>{{ library ? '编辑游戏库' : '新建游戏库' }}</h2>
      <form @submit.prevent="save">
        <label>ID<input v-model="id" :readonly="!!library" required pattern="[a-z0-9][a-z0-9_-]*"></label>
        <p v-if="library" class="muted small">保持 ID 稳定以保护既有元数据与封面关联</p>
        <label>名称<input v-model="name" required></label>
        <div class="field-label">目录路径</div>
        <div v-for="(_, index) in paths" :key="index" class="path-row"><input v-model="paths[index]" aria-label="目录路径" required><button type="button" @click="picker = index">浏览目录</button><button type="button" :disabled="paths.length === 1" @click="paths.splice(index, 1)">删除</button></div>
        <button type="button" @click="paths.push('')">+ 添加目录</button>
        <p v-if="error" class="error">{{ error }}</p>
        <div class="actions end"><button type="button" @click="emit('close')">取消</button><button class="primary" :disabled="busy">保存</button></div>
      </form>
    </section>
    <DirPickerDialog v-if="picker !== null" @close="picker = null" @select="path => { if (picker !== null) paths[picker] = path; picker = null }" />
  </div>
</template>
