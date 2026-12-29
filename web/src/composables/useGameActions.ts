import { ref, type Ref } from 'vue'
import { useRoute } from 'vue-router'
import { api, type Detail, type Game } from '../api'
import { isAdmin } from '../state/auth'
import { toast } from '../state/toast'
import { errorMessage } from '../utils/validation'

export function useGameActions(games: Ref<Game[]>) {
  const route = useRoute()
  const gameEditor = ref<{ kind: 'scrape' | 'manage'; game: Detail }>()
  const assetStamps = ref<Record<string, number>>({})
  let loadingGameEditor = false

  async function openGameEditor(kind: 'scrape' | 'manage', game: Game) {
    if (loadingGameEditor || !isAdmin.value) return
    const path = route.path
    loadingGameEditor = true
    try {
      const detail = await api.game(game.id)
      if (route.path === path && isAdmin.value) gameEditor.value = { kind, game: detail }
    } catch (e) {
      toast(`读取游戏详情失败：${errorMessage(e)}`)
    } finally {
      loadingGameEditor = false
    }
  }

  function onGameUpdated(game: Detail) {
    if (gameEditor.value) gameEditor.value.game = game
    assetStamps.value[game.id] = Date.now()
    const index = games.value.findIndex(item => item.id === game.id)
    if (index !== -1) games.value[index] = { ...game, tags: game.steam.tags }
  }

  return {
    gameEditor, assetStamps, onGameUpdated,
    openScrape: (game: Game) => openGameEditor('scrape', game),
    openManage: (game: Game) => openGameEditor('manage', game),
  }
}
