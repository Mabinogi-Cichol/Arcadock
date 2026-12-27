import type { Game, PlatformInfo } from '../api'

const families = [
  ['pc', 'PC'],
  ['nintendo', 'Nintendo'],
  ['sony', 'Sony'],
  ['sega', 'SEGA'],
  ['arcade', '街机'],
  ['other', '其他'],
]

export function groupPlatforms(platforms: PlatformInfo[]) {
  return families.map(([id, label]) => ({
    id, label, platforms: platforms.filter(platform => platform.family === id),
  })).filter(group => group.platforms.length)
}

export function platformName(platforms: PlatformInfo[], id: string, short = false) {
  const platform = platforms.find(platform => platform.id === id)
  return (short ? platform?.short_name : platform?.name) ?? id
}

export function gamePlatform(game: Game) {
  return game.platform || (game.source_kind === 'rom' ? 'unassigned' : 'pc')
}
