<script setup lang="ts">
import { ref, watch } from 'vue'
import type { Game } from '../api'
import { formatSize } from '../utils/format'
const props = defineProps<{game: Game; libraryName?: string}>()
const failed = ref(false)
watch(() => props.game.assets.cover_p, () => failed.value = false)
</script><template><RouterLink class="game-card" :to="`/games/${game.id}`"><div class="poster"><img v-if="game.assets.cover_p && !failed" :src="game.assets.cover_p" :alt="game.title" loading="lazy" @error="failed = true"><div v-else class="poster-placeholder"><span class="initial">{{ (game.title || game.folder_name).slice(0,1) }}</span><strong>{{ game.title || game.folder_name }}</strong><small v-if="!game.has_metadata">未补齐元数据</small></div></div><div class="card-info"><strong class="card-title">{{ game.title }}</strong><span class="muted">{{ game.version ? game.version + ' · ' : '' }}{{ formatSize(game.size_bytes) }}</span><span v-if="libraryName" class="chip library-badge">{{ libraryName }}</span></div></RouterLink></template>