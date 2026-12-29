<script setup lang="ts">
import { computed, onActivated, onDeactivated, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { api, type AdminLibrary, type LibraryMutationResponse } from '../../api'
import { useLibraryActions } from '../../composables/useLibraryActions'
import { catalog, refreshCatalog } from '../../state/catalog'
import { toast } from '../../state/toast'
import { libraryPath } from '../../utils/slug'
import { errorMessage } from '../../utils/validation'
import ConfirmDialog from '../ConfirmDialog.vue'
import FluentIcon from '../FluentIcon.vue'
import LibraryEditorDialog from '../LibraryEditorDialog.vue'
import LibraryImageDialog from '../LibraryImageDialog.vue'
import LibraryJobDialog from '../LibraryJobDialog.vue'
import LibraryScrapeDialog from '../LibraryScrapeDialog.vue'
import ConsoleHeading from './ConsoleHeading.vue'
import ConsoleLibraryCards from './ConsoleLibraryCards.vue'

const router = useRouter()
const route = useRoute()
const { coverUpdated: updateCover } = useLibraryActions()
const error = ref('')
const busy = ref(false)
const libraries = ref<AdminLibrary[]>([])
const loaded = ref(false)
const displayLibraries = computed<AdminLibrary[]>(() => loaded.value ? libraries.value : catalog.libraries.map(lib => ({
  ...lib, paths: [], scraper: { enabled: false, providers: [], default_mode: 'fill_missing' },
})))
const scrapingLibrary = ref<AdminLibrary | null>(null)
const jobLibrary = ref<AdminLibrary | null>(null)
const editor = ref(false)
const editing = ref<AdminLibrary | null>(null)
const deleting = ref<AdminLibrary | null>(null)
const imageEditing = ref<AdminLibrary | null>(null)
const canWriteConfig = computed(() => Boolean(catalog.overview?.config_writable))

let loading: Promise<void> | undefined
let mutationRevision = 0
let healthRevision = 0
const active = ref(false)

function loadHealth() {
  const revision = ++healthRevision
  const mutation = mutationRevision
  void api.adminLibrariesHealth().then(data => {
    if (revision !== healthRevision || mutation !== mutationRevision) return
    const paths = new Map(data.libraries.map(lib => [lib.id, lib.paths]))
    libraries.value = libraries.value.map(lib => ({ ...lib, paths: paths.get(lib.id) ?? lib.paths }))
  }).catch(() => {})
}

function loadLibraries() {
  if (loading) return loading
  healthRevision++
  const revision = mutationRevision
  loading = api.adminLibraries().then(data => {
    if (revision === mutationRevision) {
      libraries.value = data.libraries
      loaded.value = true
      loadHealth()
    }
  }).catch(e => {
    if (revision === mutationRevision) error.value = errorMessage(e)
  }).finally(() => {
    loading = undefined
  })
  return loading
}

onActivated(() => {
  active.value = true
  error.value = ''
  void loadLibraries()
})

onDeactivated(() => { active.value = false })

watch(() => catalog.libraries.filter(lib => lib.scanning).map(lib => lib.id), (scanning, previous) => {
  if (active.value && previous.some(id => !scanning.includes(id))) void loadLibraries()
})

watch([active, () => route.fullPath, () => catalog.overview?.config_writable], async ([visible, fullPath, writable]) => {
  if (!visible || route.path !== '/console' || route.query.tab !== 'libraries' || writable === undefined) return
  const { create, edit, ...query } = route.query
  if (create === undefined && edit === undefined) return

  if (writable && typeof edit === 'string') {
    await loadLibraries()
    if (!active.value || route.fullPath !== fullPath) return
    const library = libraries.value.find(lib => lib.id === edit)
    if (library) openEditLibrary(library)
    else if (!error.value) error.value = '未找到该游戏库。'
  } else if (writable && create === '1') {
    openCreateLibrary()
  }
  await router.replace({ path: route.path, query, hash: route.hash })
})

function openCreateLibrary() {
  editing.value = null
  editor.value = true
}

function openEditLibrary(lib: AdminLibrary) {
  editing.value = lib
  editor.value = true
}

function openImageDialog(lib: AdminLibrary) {
  imageEditing.value = lib
}

function openImageFromEditor() {
  if (!editing.value) return
  const current = editing.value
  editor.value = false
  imageEditing.value = current
}

function coverUpdated(url: string | null) {
  return updateCover(imageEditing, url, e => { error.value = errorMessage(e) })
}

async function changed(result: LibraryMutationResponse) {
  mutationRevision++
  libraries.value = result.libraries
  loaded.value = true
  loadHealth()
  editor.value = false
  deleting.value = null
  error.value = ''
  try {
    await refreshCatalog()
    if (catalog.libraries.some(lib => lib.scanning)) toast('已保存，后台正在扫描游戏库…')
  } catch (e) {
    error.value = errorMessage(e)
  }
}

async function removeLibrary() {
  if (!deleting.value || busy.value) return
  busy.value = true
  error.value = ''
  try {
    await changed(await api.deleteLibrary(deleting.value.id))
  } catch (e) {
    error.value = errorMessage(e)
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <ConsoleHeading title="游戏库管理">
    <button v-if="canWriteConfig" class="primary" @click="openCreateLibrary">
      <FluentIcon name="plus" /> 新建游戏库
    </button>
  </ConsoleHeading>

  <div v-if="catalog.overview?.config_mode === 'single_repo'" class="notice">
    当前以 --repo-dir 单目录模式运行，游戏库配置为只读；仍可在此触发单库扫描与修改封面图。改用 arcadock.toml 启动后即可增删游戏库与目录。
  </div>

  <p v-if="!loaded && !displayLibraries.length && !error" class="muted" role="status">正在加载游戏库…</p>
  <ConsoleLibraryCards
    v-else
    :libraries="displayLibraries"
    :loaded="loaded"
    :can-write-config="canWriteConfig"
    @scan="scrapingLibrary = $event"
    @job="jobLibrary = $event"
    @create="openCreateLibrary"
    @edit="openEditLibrary"
    @image="openImageDialog"
    @delete="deleting = $event"
    @browse="router.push(libraryPath($event))"
  />

  <p v-if="error && !deleting" class="error console-error" role="alert">{{ error }}</p>

  <LibraryScrapeDialog
    v-if="scrapingLibrary"
    :library="scrapingLibrary"
    @close="scrapingLibrary = null"
  />

  <LibraryJobDialog v-if="jobLibrary" :library="jobLibrary" @close="jobLibrary = null" />

  <LibraryEditorDialog
    v-if="editor"
    :key="editing?.id"
    :library="editing"
    @close="editor = false"
    @saved="changed"
    @edit-image="openImageFromEditor"
  />

  <LibraryImageDialog
    v-if="imageEditing"
    :library="imageEditing"
    @close="imageEditing = null"
    @updated="coverUpdated"
  />

  <ConfirmDialog
    v-if="deleting"
    label="删除游戏库"
    :title="`删除 ${deleting.name}？`"
    :busy="busy"
    :error="error"
    @close="deleting = null; error = ''"
    @confirm="removeLibrary"
  >
    仅从配置中移除游戏库，不会删除硬盘上的游戏文件或元数据。
  </ConfirmDialog>
</template>
