<script setup lang="ts">
import { onActivated, ref } from 'vue'
import { useLibraryActions } from '../../composables/useLibraryActions'
import { catalog, refreshCatalog } from '../../state/catalog'
import { errorMessage } from '../../utils/validation'
import { formatTime } from '../../utils/format'
import { gamePath, libraryPath } from '../../utils/slug'
import FluentIcon from '../FluentIcon.vue'
import ConsoleHeading from './ConsoleHeading.vue'

const { scanAll } = useLibraryActions()
const error = ref('')
const result = ref('')
const busy = ref(false)

onActivated(async () => {
  if (!catalog.overview) {
    try {
      await refreshCatalog()
    } catch (e) {
      error.value = errorMessage(e)
    }
  }
})

async function rescan() {
  if (busy.value) return
  busy.value = true
  error.value = ''
  result.value = ''
  try {
    const data = await scanAll()
    result.value = `扫描完成：耗时 ${data.duration_ms} ms · ETag ${data.etag} · ${data.scan_errors.length} 条异常`
  } catch (e) {
    error.value = errorMessage(e)
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <ConsoleHeading title="系统概览" />

  <template v-if="catalog.overview">
    <div v-if="catalog.overview.legacy_token_configured" class="notice legacy-token-notice">
      <FluentIcon name="alert" />
      <span>
        检测到已配置旧版 <code>ARCADOCK_ADMIN_TOKEN</code>，该选项已弃用，仅临时保留供无头脚本调用；Web 端现已切换为本地管理员账户登录。
      </span>
    </div>

    <div class="stats">
      <div class="surface stat">
        <span>服务状态</span>
        <strong :class="{ warning: catalog.overview.scan_errors.length }">
          {{ catalog.overview.scan_errors.length ? '含异常' : '正常' }}
        </strong>
      </div>
      <div class="surface stat">
        <span>游戏库数</span>
        <strong>{{ catalog.overview.library_count }}</strong>
      </div>
      <div class="surface stat">
        <span>总游戏数</span>
        <strong>{{ catalog.overview.game_count }}</strong>
      </div>
      <div class="surface stat">
        <span>扫描异常数</span>
        <strong :class="{ error: catalog.overview.scan_errors.length }">
          {{ catalog.overview.scan_errors.length }}
        </strong>
      </div>
    </div>

    <p class="muted scan-time">
      配置模式：{{ catalog.overview.config_mode === 'file' ? '配置文件 (arcadock.toml)' : '单目录只读 (--repo-dir)' }}
      · 数据目录：{{ catalog.overview.data_dir }}
      · 最近扫描：{{ formatTime(catalog.overview.scanned_at) }}
    </p>

    <div class="ops-columns">
      <section class="surface panel">
        <h2>游戏库统计</h2>
        <div class="table-wrap">
          <table>
            <thead>
              <tr>
                <th>库名称</th>
                <th>ID</th>
                <th>源目录</th>
                <th>游戏</th>
                <th>异常</th>
              </tr>
            </thead>
            <tbody>
              <tr
                v-for="lib in catalog.libraries"
                :key="lib.id"
                tabindex="0"
                @click="$router.push(libraryPath(lib))"
                @keydown.enter="$router.push(libraryPath(lib))"
              >
                <td>{{ lib.name }}</td>
                <td>{{ lib.id }}</td>
                <td>{{ lib.path_count }}</td>
                <td>{{ lib.game_count }}</td>
                <td :class="{ error: lib.error_count }">{{ lib.error_count }}</td>
              </tr>
            </tbody>
          </table>
        </div>
      </section>

      <section class="surface panel">
        <h2>重新扫描游戏库</h2>
        <p class="muted small">
          重新读取配置并只读扫描所有源目录，扫描完成后原子更新内存索引。
        </p>
        <button class="primary" :disabled="busy" @click="rescan">
          <FluentIcon name="refresh" /> {{ busy ? '正在扫描…' : '立即重新扫描' }}
        </button>
        <p v-if="result" class="success scan-result">{{ result }}</p>
      </section>
    </div>

    <section class="surface panel errors">
      <h2>
        扫描异常诊断
        <span class="count">{{ catalog.overview.scan_errors.length }}</span>
      </h2>
      <p v-if="!catalog.overview.scan_errors.length" class="success">
        所有游戏库与元数据均扫描正常
      </p>
      <div
        v-for="(item, i) in catalog.overview.scan_errors"
        :key="i"
        class="error-row"
      >
        <span class="badge">{{ item.item_id ? '元数据异常' : '目录源异常' }}</span>
        {{ catalog.libraries.find(lib => lib.id === item.library_id)?.name || '已移除的游戏库' }}
        <span>· {{ item.item_title || item.path.split(/[\\/]+/).filter(Boolean).pop() || item.path }}</span>
        <RouterLink
          v-if="item.item_id"
          class="text-button"
          :to="{ path: gamePath({ id: item.item_id, title: item.item_title }), query: { manage: '1' } }"
        >
          前往修正 →
        </RouterLink>
        <RouterLink
          v-else-if="item.library_id"
          class="text-button manage-directory"
          :to="{ path: '/console', query: { tab: 'libraries', edit: item.library_id } }"
        >
          管理目录 →
        </RouterLink>
        <p>路径：{{ item.path }}</p>
        <p>原因：{{ item.reason }}</p>
      </div>
    </section>
  </template>
  <p v-else class="muted">正在加载系统概览…</p>

  <p v-if="error" class="error console-error" role="alert">{{ error }}</p>
</template>

<style scoped>
.stats {
  display: grid;
  grid-template-columns: repeat(4,1fr);
  gap: 14px;
}
.stat {
  padding: 22px;
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.stat span {
  font-size: 12px;
  color: var(--muted);
}
.stat strong {
  font-size: 25px;
}
.scan-time {
  font-size: 12px;
  margin: 18px 0 28px;
  overflow-wrap: anywhere;
}
.ops-columns {
  display: grid;
  grid-template-columns: 1.4fr 1fr;
  gap: 16px;
}
.table-wrap {
  overflow-x: auto;
}
table {
  width: 100%;
  border-collapse: collapse;
  text-align: left;
  font-size: 13px;
}
th, td {
  padding: 12px 8px;
  border-bottom: 1px solid var(--line);
}
th {
  color: var(--muted);
  font-weight: 500;
}
tbody tr {
  cursor: pointer;
}
.errors {
  margin-top: 16px;
}
.error-row {
  padding: 15px;
  border-top: 1px solid var(--line);
  font-size: 13px;
  overflow-wrap: anywhere;
}
.error-row p {
  margin: 8px 0 0;
  color: var(--muted);
}
.manage-directory { float: right; margin-left: 8px; }
@media(max-width:1023px) {
  .ops-columns {
    grid-template-columns: 1fr;
  }
  .stats {
    grid-template-columns: repeat(2,1fr);
  }
}
@media(max-width:560px) {
  .scan-time span {
    display: block;
  }
  .stat {
    padding: 16px;
  }
}
.stat strong, table { font-variant-numeric: tabular-nums; }
tbody tr { transition: background-color var(--dur-fast) ease; }

.legacy-token-notice {
  display: flex;
  align-items: flex-start;
  gap: 10px;
  margin-bottom: 18px;
  font-size: 13px;
  line-height: 1.5;
  border-color: var(--warning-stroke);
}

.legacy-token-notice .fluent-icon {
  color: var(--warning);
  margin-top: 2px;
}

.scan-result {
  margin: 12px 0 0;
  font-size: 13px;
}
</style>
