<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import type { ScrapeItemStatus, ScrapeJobItem } from '../api'
import { gamePath } from '../utils/slug'
import FluentIcon from './FluentIcon.vue'

const props = defineProps<{ jobId: string; items: ScrapeJobItem[] }>()
const emit = defineEmits<{ navigate: [] }>()
type Filter = 'all' | ScrapeItemStatus
const labels: Record<ScrapeItemStatus, string> = { failed: '失败', unmatched: '未匹配', skipped: '跳过', succeeded: '成功' }
const tabs: Filter[] = ['all', 'failed', 'unmatched', 'succeeded', 'skipped']
const order: ScrapeItemStatus[] = ['failed', 'unmatched', 'skipped', 'succeeded']
const selected = ref<Filter>('all')
const query = ref('')
const collapsed = ref<ScrapeItemStatus[]>([])
const expanded = ref<string[]>([])
const counts = computed(() => {
  const result = { all: props.items.length, failed: 0, unmatched: 0, succeeded: 0, skipped: 0 }
  for (const item of props.items) result[item.status]++
  return result
})
const filtered = computed(() => {
  const text = query.value.trim().toLowerCase()
  return props.items.filter(item => (selected.value === 'all' || item.status === selected.value)
    && (!text || (item.item_title || '').toLowerCase().includes(text) || item.warnings.some(warning => warning.toLowerCase().includes(text))))
})
const groups = computed(() => order.map(status => ({ status, items: filtered.value.filter(item => item.status === status) })).filter(group => group.items.length))
function toggle<T>(list: T[], value: T) {
  const index = list.indexOf(value)
  if (index === -1) list.push(value)
  else list.splice(index, 1)
}
function reset() { selected.value = 'all'; query.value = '' }
watch(() => props.jobId, () => { reset(); collapsed.value = []; expanded.value = [] })
</script>

<template>
  <div class="result-panel">
    <div class="result-toolbar">
      <div class="result-tabs" role="tablist" aria-label="结果状态筛选">
        <button v-for="tab in tabs" :key="tab" type="button" role="tab" :aria-selected="selected === tab"
          :class="['result-tab', `status-${tab}`, { selected: selected === tab, empty: counts[tab] === 0 }]" @click="selected = tab">
          <span class="status-dot" />{{ tab === 'all' ? '全部' : labels[tab] }} <span class="count">{{ counts[tab] }}</span>
        </button>
      </div>
      <div class="result-search">
        <input v-model="query" type="search" placeholder="搜索标题或诊断信息" aria-label="搜索标题或诊断信息" />
        <button v-if="query" type="button" class="clear-search" aria-label="清空搜索" @click="query = ''">×</button>
      </div>
    </div>
    <div class="result-list">
      <div v-if="!filtered.length" class="empty-state">
        <p>{{ items.length ? '没有符合筛选条件的结果。' : '暂无已处理的游戏。' }}</p>
        <button v-if="items.length || query || selected !== 'all'" type="button" @click="reset">重置筛选</button>
      </div>
      <section v-for="group in groups" :key="group.status" :class="`status-${group.status}`">
        <button v-if="selected === 'all'" type="button" class="group-heading" :aria-expanded="!collapsed.includes(group.status)" @click="toggle(collapsed, group.status)">
          <FluentIcon :name="collapsed.includes(group.status) ? 'chevron-right' : 'chevron-down'" />
          <span class="status-dot" />{{ labels[group.status] }} <span class="group-count">{{ group.items.length }}</span>
        </button>
        <template v-if="selected !== 'all' || !collapsed.includes(group.status)">
          <div v-for="item in group.items" :key="item.item_id" class="result-row">
            <div class="row-main">
              <RouterLink :to="gamePath({ id: item.item_id, title: item.item_title })" :title="item.item_title || '已移除的游戏'" @click="emit('navigate')">{{ item.item_title || '已移除的游戏' }}</RouterLink>
              <span class="status-badge">{{ labels[item.status] }}</span>
            </div>
            <div v-if="item.warnings.length" class="warning-row">
              <div class="warning-text" :class="{ expanded: expanded.includes(item.item_id) }">
                <template v-if="expanded.includes(item.item_id)"><div v-for="(warning, index) in item.warnings" :key="index">{{ warning }}</div></template>
                <template v-else>{{ item.warnings[0] }}</template>
              </div>
              <button v-if="item.warnings.length > 1 || item.warnings[0].length > 56" type="button" class="warning-toggle" :aria-expanded="expanded.includes(item.item_id)" @click="toggle(expanded, item.item_id)">{{ expanded.includes(item.item_id) ? '收起' : '展开' }}</button>
            </div>
          </div>
        </template>
      </section>
    </div>
  </div>
</template>

<style scoped>
.result-panel { display: flex; flex-direction: column; flex: 1; min-height: 0; min-width: 0; margin-top: 12px; }
.result-toolbar { display: flex; flex-wrap: wrap; justify-content: space-between; align-items: center; gap: 8px; padding-bottom: 8px; }
.result-tabs { display: flex; flex-wrap: wrap; gap: 2px; min-width: 0; }
.result-tab { display: inline-flex; align-items: center; gap: 4px; padding: 5px 6px; min-height: 32px; border: 0; background: transparent; color: var(--text-secondary); font-size: 12px; }
.result-tab.selected { background: var(--control-rest); color: var(--text-primary); }
.result-tab.empty:not(.selected) { opacity: .55; }
.status-all { --status-color: var(--text-secondary); --status-fill: var(--control-rest); }
.status-failed { --status-color: var(--danger); --status-fill: var(--danger-fill); }
.status-unmatched { --status-color: var(--warning); --status-fill: var(--warning-fill); }
.status-succeeded { --status-color: var(--success); --status-fill: var(--success-fill); }
.status-skipped { --status-color: var(--text-secondary); --status-fill: var(--control-rest); }
.status-dot { flex: none; width: 7px; height: 7px; border-radius: 50%; background: var(--status-color); }
.count, .group-count { font-variant-numeric: tabular-nums; }
.result-search { position: relative; flex: 0 1 190px; min-width: 0; }
.result-search input { width: 100%; min-width: 0; padding-right: 30px; }
.result-search input::-webkit-search-cancel-button { display: none; }
.clear-search { position: absolute; right: 2px; top: 50%; transform: translateY(-50%); padding: 2px 8px; border: 0; background: transparent; }
.result-list { flex: 1; min-height: 0; overflow-y: auto; border: 1px solid var(--stroke-subtle); border-radius: 10px; background: var(--layer-default); }
.group-heading { width: 100%; display: flex; align-items: center; justify-content: flex-start; gap: 7px; padding: 8px 10px; border: 0; border-radius: 0; background: var(--layer-secondary); text-align: left; font-weight: 600; }
.group-heading:hover { background: var(--control-hover); }
.group-count { padding: 1px 6px; border-radius: 999px; background: var(--control-rest); color: var(--text-secondary); font-size: 12px; }
.result-row { padding: 9px 10px; border-top: 1px solid var(--stroke-subtle); }
.result-row:hover { background: var(--control-hover); }
.row-main { display: flex; align-items: center; justify-content: space-between; gap: 12px; min-width: 0; }
.row-main a { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.status-badge { flex: none; color: var(--status-color); background: var(--status-fill); padding: 2px 8px; border-radius: 999px; font-size: 12px; }
.warning-row { display: flex; align-items: start; gap: 8px; margin-top: 5px; color: var(--text-secondary); font-size: 12px; }
.warning-text { flex: 1; min-width: 0; padding-left: 8px; border-left: 2px solid var(--stroke-subtle); overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
.warning-text.expanded { white-space: normal; overflow-wrap: anywhere; }
.warning-toggle { flex: none; border: 0; padding: 0 4px; min-height: 0; background: transparent; color: var(--text-secondary); font-size: 12px; }
.empty-state { padding: 16px 8px; color: var(--text-secondary); font-size: 13px; }
.empty-state p { margin: 0 0 8px; }
@media (max-width: 600px) {
  .result-search { flex: 1 1 100%; }
}
</style>
