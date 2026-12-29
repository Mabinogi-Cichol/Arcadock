<script setup lang="ts">
import { computed, onDeactivated, reactive } from 'vue'
import type { AdminLibrary } from '../../api'
import { isPathOnline, pathHealth } from '../../utils/libraryPath'
import { useContextMenu } from '../../composables/useContextMenu'
import { catalog } from '../../state/catalog'
import { activeScrapeJobs, jobPercent, scanPercent } from '../../state/tasks'
import { formatSize } from '../../utils/format'
import FluentIcon from '../FluentIcon.vue'
import LibraryCover from '../LibraryCover.vue'
import ProgressRing from '../ProgressRing.vue'

const props = defineProps<{ libraries: AdminLibrary[]; canWriteConfig: boolean; loaded: boolean }>()
type LibraryAction = 'browse' | 'job' | 'scan' | 'edit' | 'image' | 'delete'
const emit = defineEmits<{ (event: LibraryAction, library: AdminLibrary): void; (event: 'create'): void }>()

const { openMenu: openMenuId, toggle: toggleCardMenu, close: closeCardMenu } =
  useContextMenu<string>(target => Boolean(target.closest('.card-menu-anchor')))
onDeactivated(closeCardMenu)

const expandedPaths = reactive(new Set<string>())

function act(action: LibraryAction, library: AdminLibrary) {
  closeCardMenu()
  emit(action, library)
}

const libraryCards = computed(() => props.libraries.map(lib => {
  const summary = catalog.libraries.find(library => library.id === lib.id)
  const liveLib: AdminLibrary = summary
    ? {
        ...lib,
        game_count: summary.game_count,
        total_size_bytes: summary.total_size_bytes,
        cover_url: summary.cover_url,
        preview_covers: summary.preview_covers,
        scanning: summary.scanning,
        scan_progress: summary.scan_progress,
      }
    : lib
  const scanning = Boolean(summary?.scanning)
  const job = activeScrapeJobs.value.find(job => job.library_id === lib.id)
  const progressPercent = scanning ? scanPercent(liveLib) : (job ? jobPercent(job) : undefined)
  return {
    lib: liveLib,
    scanning,
    job,
    progressPercent,
    previewCovers: liveLib.preview_covers,
  }
}))

function onlinePathCount(lib: AdminLibrary) {
  return lib.paths.filter(isPathOnline).length
}

function offlinePathCount(lib: AdminLibrary) {
  return lib.paths.filter(path => pathHealth(path) === 'offline').length
}

function healthStatus(lib: AdminLibrary): { label: string; kind: 'ok' | 'warn' | 'unknown' } {
  if (!props.loaded || lib.paths.some(path => pathHealth(path) === 'unknown')) return { label: '检测中…', kind: 'unknown' }
  const offline = offlinePathCount(lib)
  if (offline > 0) {
    return { label: `${offline} 离线`, kind: 'warn' }
  }
  if (lib.error_count > 0) {
    return { label: `${lib.error_count} 异常`, kind: 'warn' }
  }
  return { label: '在线', kind: 'ok' }
}

function togglePaths(id: string) {
  if (expandedPaths.has(id)) expandedPaths.delete(id)
  else expandedPaths.add(id)
}
</script>

<template>
  <div class="library-card-grid">
    <article
      v-for="{ lib, scanning, job, progressPercent, previewCovers } in libraryCards"
      :key="lib.id"
      class="surface library-manage-card"
      :class="{ 'is-menu-open': openMenuId === lib.id }"
    >
      <div class="library-card-media" @click="act('browse', lib)">
        <LibraryCover
          :key="JSON.stringify(previewCovers)"
          :library-id="lib.id"
          :name="lib.name"
          :cover-url="lib.cover_url"
          :preview-covers="previewCovers"
        />

        <button
          v-if="scanning || job"
          type="button"
          class="modal-surface library-job-badge"
          :aria-label="scanning
            ? (progressPercent !== undefined
              ? `「${lib.name}」扫描 ${progressPercent}%，查看明细`
              : `「${lib.name}」正在扫描，查看明细`)
            : job && `「${lib.name}」刮削 ${progressPercent}%，查看明细`"
          @click.stop="act('job', lib)"
        >
          <ProgressRing :percent="progressPercent" />
        </button>

        <span
          class="health-pill"
          :class="`is-${healthStatus(lib).kind}`"
        >
          <span v-if="healthStatus(lib).kind !== 'unknown'" class="status-dot" :class="healthStatus(lib).kind === 'warn' ? 'is-offline' : 'is-online'"></span>
          {{ healthStatus(lib).label }}
        </span>

        <div class="card-menu-anchor" @click.stop>
          <button
            type="button"
            class="card-menu-trigger"
            aria-haspopup="menu"
            :aria-expanded="openMenuId === lib.id"
            :aria-label="`${lib.name} 更多操作`"
            @click.stop="toggleCardMenu(lib.id)"
          >
            <FluentIcon name="more" />
          </button>

          <Transition name="fade-scale">
            <div
              v-if="openMenuId === lib.id"
              class="card-dropdown modal-surface"
              role="menu"
              @click.stop
            >
              <button
                type="button"
                class="dropdown-item"
                role="menuitem"
                :disabled="scanning || !!job"
                @click="act('scan', lib)"
              >
                <span class="dropdown-item-label">
                  <FluentIcon name="refresh" :class="{ spinning: scanning }" />
                  <span>扫描此库</span>
                </span>
              </button>

              <button type="button" class="dropdown-item" role="menuitem" @click="act('job', lib)">
                <span class="dropdown-item-label">
                  <FluentIcon name="list-view" />
                  <span>查看最近刮削记录</span>
                </span>
              </button>

              <button
                type="button"
                class="dropdown-item"
                role="menuitem"
                :disabled="!canWriteConfig || !loaded"
                @click="act('edit', lib)"
              >
                <span class="dropdown-item-label">
                  <FluentIcon name="edit" />
                  <span>管理设置与目录</span>
                </span>
              </button>

              <button
                type="button"
                class="dropdown-item"
                role="menuitem"
                :disabled="!loaded"
                @click="act('image', lib)"
              >
                <span class="dropdown-item-label">
                  <FluentIcon name="image" />
                  <span>修改封面图</span>
                </span>
              </button>

              <button
                type="button"
                class="dropdown-item"
                role="menuitem"
                @click="act('browse', lib)"
              >
                <span class="dropdown-item-label">
                  <FluentIcon name="external" />
                  <span>前往浏览</span>
                </span>
              </button>

              <template v-if="canWriteConfig">
                <div class="dropdown-divider"></div>
                <button
                  type="button"
                  class="dropdown-item dropdown-item-danger"
                  role="menuitem"
                  :disabled="!loaded || libraries.length === 1"
                  :title="libraries.length === 1 ? '至少需保留一个游戏库，无法删除最后一个游戏库' : undefined"
                  @click="act('delete', lib)"
                >
                  <span class="dropdown-item-label">
                    <FluentIcon name="trash" />
                    <span>删除游戏库</span>
                  </span>
                </button>
              </template>
            </div>
          </Transition>
        </div>
      </div>

      <div class="library-card-body">
        <div class="library-card-head">
          <h2 class="library-card-title" :title="lib.name">{{ lib.name }}</h2>
          <button
            type="button"
            class="text-button paths-toggle-btn"
            :aria-expanded="expandedPaths.has(lib.id)"
            @click="togglePaths(lib.id)"
          >
            <FluentIcon :name="expandedPaths.has(lib.id) ? 'chevron-down' : 'chevron-right'" />
            <span>路径</span>
          </button>
        </div>

        <p class="library-card-meta muted small">
          <span>{{ lib.game_count }} 款</span>
          <span>·</span>
          <span>{{ formatSize(lib.total_size_bytes) }}</span>
          <span>·</span>
          <span :class="{ error: offlinePathCount(lib) > 0 }">
            {{ healthStatus(lib).kind === 'unknown' ? '检测中…' : `${onlinePathCount(lib)}/${lib.paths.length} 在线` }}
          </span>
        </p>

        <Transition name="fade-slide">
          <div v-if="expandedPaths.has(lib.id)" class="library-card-paths">
            <div
              v-for="path in lib.paths"
              :key="path.raw"
              class="library-path-row"
            >
              <span
                v-if="pathHealth(path) !== 'unknown'" class="status-dot"
                :class="isPathOnline(path) ? 'is-online' : 'is-offline'"
              ></span>
              <div class="library-path-text">
                <div class="path-raw">
                  <span :class="pathHealth(path) === 'unknown' ? 'muted' : isPathOnline(path) ? 'success' : 'error'">
                    {{ pathHealth(path) === 'unknown' ? '检测中' : isPathOnline(path) ? '在线' : '离线' }}
                  </span>
                  {{ path.raw }}
                </div>
                <div class="muted small path-resolved">{{ path.resolved }}</div>
              </div>
            </div>
          </div>
        </Transition>
      </div>
    </article>

    <button
      v-if="canWriteConfig"
      type="button"
      class="library-add-card"
      @click="closeCardMenu(); emit('create')"
    >
      <div class="library-add-card-inner">
        <span class="add-card-icon">
          <FluentIcon name="plus" />
        </span>
        <strong>添加游戏库</strong>
        <span class="muted small">挂载一个或多个只读目录源</span>
      </div>
    </button>
  </div>
</template>

<style scoped>
.library-card-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(280px, 1fr));
  gap: 18px;
}

.library-manage-card {
  position: relative;
  border-radius: var(--radius-card);
  overflow: visible;
  display: flex;
  flex-direction: column;
  transition: transform 200ms var(--ease-out-expo), box-shadow 200ms ease, border-color 160ms ease;
}

.library-manage-card.is-menu-open {
  z-index: 10;
}

.library-card-media {
  position: relative;
  border-radius: var(--radius-card) var(--radius-card) 0 0;
  cursor: pointer;
}

.library-card-media > .library-cover {
  border-radius: var(--radius-card) var(--radius-card) 0 0;
}

.health-pill {
  position: absolute;
  top: 10px;
  left: 10px;
  z-index: 2;
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 4px 10px;
  border-radius: 999px;
  font-size: 11px;
  font-weight: 600;
  line-height: 1.2;
  color: var(--media-text);
  background: var(--media-badge-bg);
  border: 1px solid var(--media-badge-stroke);
  backdrop-filter: blur(12px);
}

.health-pill.is-ok {
  opacity: 0.78;
}

.health-pill.is-warn {
  background: var(--media-danger-bg);
  border-color: var(--media-danger-stroke);
}

.health-pill.is-warn .status-dot {
  background: var(--media-text);
}

.library-card-body {
  padding: 14px 16px 16px;
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.library-card-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
}

.library-card-title {
  margin: 0;
  font-size: 16px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.paths-toggle-btn {
  flex: none;
  display: inline-flex;
  align-items: center;
  gap: 2px;
  font-size: 12px;
  padding: 2px 4px;
}

.paths-toggle-btn .fluent-icon {
  width: 14px;
  height: 14px;
}

@media (any-pointer: coarse) {
  .paths-toggle-btn {
    min-width: 36px;
    min-height: 36px;
  }
}

.library-card-meta {
  margin: 0;
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
}

.library-card-paths {
  margin-top: 8px;
  padding-top: 10px;
  border-top: 1px solid var(--stroke-subtle);
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.library-path-row {
  display: flex;
  align-items: flex-start;
  gap: 8px;
}

.library-path-row .status-dot {
  margin-top: 5px;
}

.library-path-text {
  min-width: 0;
  flex: 1;
}

.path-raw {
  font-size: 12px;
  overflow-wrap: anywhere;
}

.path-resolved {
  overflow-wrap: anywhere;
  margin-top: 2px;
}

.library-add-card {
  min-height: 220px;
  border: 1.5px dashed var(--stroke-elevation);
  border-radius: var(--radius-card);
  background: transparent;
  color: var(--text-primary);
  padding: 24px;
  display: flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  box-shadow: none;
}

.library-add-card:hover {
  border-color: var(--accent);
  background: var(--accent-subtle);
}

.library-add-card-inner {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 8px;
  text-align: center;
}

.add-card-icon {
  width: 44px;
  height: 44px;
  border-radius: 999px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  background: var(--control-rest);
  border: 1px solid var(--stroke-subtle);
}

.add-card-icon .fluent-icon {
  width: 22px;
  height: 22px;
}

@media (hover: hover) and (pointer: fine) {
  .library-manage-card:hover :deep(.library-cover-img.loaded) {
    transform: scale(1.03);
  }
}

@media (prefers-reduced-motion: reduce) {
  .library-manage-card {
    transition-duration: 100ms !important;
  }
  .library-manage-card:hover :deep(.library-cover-img.loaded) {
    transform: none !important;
  }
}

@media (prefers-reduced-transparency: reduce) {
  .health-pill {
    backdrop-filter: none;
    background: var(--acrylic-fallback);
    color: var(--text-primary);
  }
}

@media (max-width: 560px) {
  .library-card-grid {
    grid-template-columns: 1fr;
  }
}

.library-card-grid:not(:has(.library-card-paths)) { grid-auto-rows: 1fr; }

.library-card-media > .library-job-badge {
  position: absolute;
  right: 10px;
  bottom: 10px;
  display: grid;
  place-items: center;
  width: 44px;
  height: 44px;
  padding: 0;
  border-radius: 50%;
}
</style>
