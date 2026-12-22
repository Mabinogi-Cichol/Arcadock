export function libraryPath(library: { id: string; slug?: string }) {
  return `/libraries/${encodeURIComponent(library.slug || library.id)}`
}

export function gamePath(game: { id: string; title?: string }) {
  const id = encodeURIComponent(game.id)
  if (game.title === undefined) return `/games/${id}`

  const normalized = game.title.normalize('NFKC').toLowerCase().replace(/[^\p{L}\p{M}\p{N}]+/gu, '-')
  const slug = Array.from(normalized.replace(/^-/, '')).slice(0, 64).join('').replace(/-$/, '')
  return `/games/${encodeURIComponent(slug || 'game')}~${id}`
}
