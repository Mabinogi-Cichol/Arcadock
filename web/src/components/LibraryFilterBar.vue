<script setup lang="ts">
import FluentIcon from './FluentIcon.vue'
import { platforms } from '../state/meta'
import { platformName } from '../utils/platform'

const search = defineModel<string>('search', { required: true })
const tag = defineModel<string>('tag', { required: true })
const metaFilter = defineModel<'all' | 'complete' | 'pending'>('metaFilter', { required: true })
const sortBy = defineModel<'title' | 'size' | 'folder' | 'metadata'>('sortBy', { required: true })
const sortDir = defineModel<'asc' | 'desc'>('sortDir', { required: true })
const viewMode = defineModel<'poster' | 'wide' | 'list'>('viewMode', { required: true })
const tagsExpanded = defineModel<boolean>('tagsExpanded', { required: true })
const tagSearch = defineModel<string>('tagSearch', { required: true })
defineProps<{
  categories: string[]; selectedCategory: string; category: string
  showPlatformFilter: boolean; platformFilter: string; platformCounts: Map<string, number>
  gameCount: number; tags: [string, number][]; visibleTags: readonly (readonly [string, number])[]
  hasActiveFilter: boolean
}>()
const emit = defineEmits<{ category: [value: string]; platform: [value: string]; clear: [] }>()
function toggleSortDir() { sortDir.value = sortDir.value === 'asc' ? 'desc' : 'asc' }
function setCategory(value: string) { emit('category', value) }
function clearFilters() { emit('clear') }
</script>

<template>
    <div class="browse-toolbar">
      <div class="search toolbar-search">
        <FluentIcon name="search" />
        <input v-model="search" aria-label="搜索游戏" placeholder="搜索标题、文件夹或标签">
        <Transition name="fade-scale">
          <button
            v-if="search"
            type="button"
            class="icon-button"
            aria-label="清空搜索"
            @click="search = ''"
          >
            <FluentIcon name="close" />
          </button>
        </Transition>
      </div>

      <div class="toolbar-controls">
        <select
          v-if="categories.length"
          :value="selectedCategory"
          aria-label="目录分类"
          class="sort-select category-select"
          @change="setCategory(($event.target as HTMLSelectElement).value)"
        >
          <option value="">全部分类</option>
          <option v-if="category && !categories.includes(selectedCategory)" :value="category">{{ category }}</option>
          <option v-for="path in categories" :key="path" :value="path">{{ path.split('/').join(' / ') }}</option>
        </select>

        <div class="sort-control">
          <select v-model="sortBy" aria-label="排序方式" class="sort-select">
            <option value="title">标题</option>
            <option value="size">体积</option>
            <option value="folder">文件夹名</option>
            <option value="metadata">元数据状态</option>
          </select>
          <button
            type="button"
            class="sort-dir-btn"
            :aria-label="sortDir === 'asc' ? '当前升序，点击切换降序' : '当前降序，点击切换升序'"
            :title="sortDir === 'asc' ? '升序' : '降序'"
            @click="toggleSortDir"
          >
            <FluentIcon :name="sortDir === 'asc' ? 'sort-asc' : 'sort-desc'" />
          </button>
        </div>

        <div class="segmented-control" role="group" aria-label="切换视图">
          <button
            type="button"
            class="segmented-btn"
            :class="{ active: viewMode === 'poster' }"
            :aria-pressed="viewMode === 'poster'"
            title="竖版海报"
            aria-label="竖版海报视图"
            @click="viewMode = 'poster'"
          >
            <FluentIcon name="poster-view" />
          </button>
          <button
            type="button"
            class="segmented-btn"
            :class="{ active: viewMode === 'wide' }"
            :aria-pressed="viewMode === 'wide'"
            title="宽屏横版"
            aria-label="宽屏横版视图"
            @click="viewMode = 'wide'"
          >
            <FluentIcon name="wide-view" />
          </button>
          <button
            type="button"
            class="segmented-btn"
            :class="{ active: viewMode === 'list' }"
            :aria-pressed="viewMode === 'list'"
            title="紧凑列表"
            aria-label="紧凑列表视图"
            @click="viewMode = 'list'"
          >
            <FluentIcon name="list-view" />
          </button>
        </div>
      </div>
    </div>

    <div class="filters library-filters">
      <div class="filter-group">
        <span class="muted small">状态</span>
        <button
          type="button"
          class="chip"
          :class="{ active: metaFilter === 'all' }"
          @click="metaFilter = 'all'"
        >
          全部
        </button>
        <button
          type="button"
          class="chip"
          :class="{ active: metaFilter === 'complete' }"
          @click="metaFilter = 'complete'"
        >
          已补齐
        </button>
        <button
          type="button"
          class="chip"
          :class="{ active: metaFilter === 'pending' }"
          @click="metaFilter = 'pending'"
        >
          待补齐
        </button>
      </div>

      <div v-if="showPlatformFilter" class="filter-group" role="group" aria-label="平台">
        <span class="muted small">平台</span>
        <button type="button" class="chip" :class="{ active: !platformFilter }"
          :aria-pressed="!platformFilter" @click="emit('platform', '')">
          全部 <span class="tag-count">{{ gameCount }}</span>
        </button>
        <button v-for="[id, count] in platformCounts" :key="id" type="button" class="chip"
          :class="{ active: platformFilter === id }" :aria-pressed="platformFilter === id"
          @click="emit('platform', platformFilter === id ? '' : id)">
          {{ id === 'unassigned' ? '未指定平台' : platformName(platforms, id, true) }}
          <span class="tag-count">{{ count }}</span>
        </button>
      </div>

      <div v-if="tags.length || tag" class="filter-group">
        <span class="muted small">标签</span>
        <button
          type="button"
          class="chip"
          :class="{ active: !tag }"
          @click="tag = ''"
        >
          全部
        </button>
        <input
          v-if="tagsExpanded && tags.length > 20"
          v-model="tagSearch"
          class="tag-filter-input"
          aria-label="筛选标签"
          placeholder="筛选标签"
        >
        <button
          v-for="[name, count] in visibleTags"
          :key="name"
          type="button"
          class="chip"
          :class="{ active: tag === name }"
          :aria-pressed="tag === name"
          @click="tag = tag === name ? '' : name"
        >
          {{ name }} <span class="tag-count">{{ count }}</span>
        </button>
        <button
          v-if="tags.length > 10"
          type="button"
          class="text-button"
          :aria-expanded="tagsExpanded"
          @click="tagsExpanded = !tagsExpanded; tagSearch = ''"
        >
          {{ tagsExpanded ? '收起 ▴' : `展开全部 (共 ${tags.length} 个) ▾` }}
        </button>
      </div>

      <Transition name="fade-scale">
        <button
          v-if="hasActiveFilter"
          type="button"
          class="text-button"
          @click="clearFilters"
        >
          清空筛选
        </button>
      </Transition>
    </div>

</template>

<style scoped>
.filters {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  margin-bottom: 26px;
}
.browse-toolbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 14px;
  flex-wrap: wrap;
  margin-bottom: 16px;
}

.toolbar-search {
  flex: 1 1 260px;
  max-width: 380px;
}

.toolbar-controls {
  display: flex;
  align-items: center;
  gap: 10px;
  flex-wrap: wrap;
}

.sort-control {
  display: inline-flex;
  align-items: center;
  gap: 6px;
}

.sort-select {
  width: auto;
  min-width: 120px;
  padding: 8px 12px;
  background: var(--surface);
}

.sort-dir-btn {
  width: 38px;
  height: 38px;
  padding: 0;
}

.segmented-control {
  display: inline-flex;
  align-items: center;
  padding: 3px;
  border-radius: 9px;
  background: var(--control-rest);
  border: 1px solid var(--stroke-subtle);
  gap: 2px;
}

.segmented-btn {
  width: 34px;
  height: 32px;
  padding: 0;
  border: 0;
  border-radius: 6px;
  background: transparent;
  box-shadow: none;
  color: var(--text-secondary);
}

.segmented-btn.active {
  background: var(--accent);
  color: var(--accent-text);
}

.library-filters {
  display: flex;
  align-items: center;
  gap: 12px 18px;
  flex-wrap: wrap;
  margin-bottom: 22px;
}

.filter-group {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
@media (max-width: 560px) {
  .toolbar-search { max-width: none; }
}
.library-filters input.tag-filter-input {
  width: min(138px, 100%);
  min-height: 28px;
  padding: 3px 8px;
  font-size: 12px;
}

.library-filters .tag-count {
  opacity: .72;
  font-variant-numeric: tabular-nums;
}

.category-select {
  max-width: min(280px, 100%);
}
</style>
