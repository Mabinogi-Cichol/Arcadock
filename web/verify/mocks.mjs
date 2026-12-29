export const presets = ['default', 'empty', 'overflow', 'uninitialized', 'guest']

const apiPrefix = '/api/v1'
const timestamp = '2026-01-15T08:30:00Z'
const platforms = [
  ["pc", "PC (Windows / Linux)", "PC", "pc"],
  ["dos", "MS-DOS", "DOS", "pc"],
  ["switch", "Nintendo Switch", "Switch", "nintendo"],
  ["wiiu", "Nintendo Wii U", "Wii U", "nintendo"],
  ["wii", "Nintendo Wii", "Wii", "nintendo"],
  ["gc", "GameCube", "GC", "nintendo"],
  ["3ds", "Nintendo 3DS", "3DS", "nintendo"],
  ["nds", "Nintendo DS", "NDS", "nintendo"],
  ["gba", "Game Boy Advance", "GBA", "nintendo"],
  ["gbc", "Game Boy Color", "GBC", "nintendo"],
  ["gb", "Game Boy", "GB", "nintendo"],
  ["n64", "Nintendo 64", "N64", "nintendo"],
  ["snes", "Super Nintendo", "SNES", "nintendo"],
  ["nes", "NES / FC", "NES", "nintendo"],
  ["ps3", "PlayStation 3", "PS3", "sony"],
  ["ps2", "PlayStation 2", "PS2", "sony"],
  ["psx", "PlayStation", "PS1", "sony"],
  ["psp", "PlayStation Portable", "PSP", "sony"],
  ["psvita", "PlayStation Vita", "PSV", "sony"],
  ["dreamcast", "Sega Dreamcast", "DC", "sega"],
  ["saturn", "Sega Saturn", "Saturn", "sega"],
  ["megadrive", "Mega Drive / Genesis", "MD", "sega"],
  ["mastersystem", "Master System", "SMS", "sega"],
  ["gamegear", "Game Gear", "GG", "sega"],
  ["arcade", "Arcade (MAME / FBNeo)", "Arcade", "arcade"],
  ["neogeo", "Neo Geo", "Neo Geo", "arcade"],
  ["pcengine", "PC Engine / TG-16", "PCE", "other"],
  ["ngp", "Neo Geo Pocket", "NGP", "other"],
  ["wonderswan", "WonderSwan", "WS", "other"],
  ["atari2600", "Atari 2600", "Atari 2600", "other"],
  ["xbox", "Xbox", "Xbox", "other"],
  ["xbox360", "Xbox 360", "X360", "other"],
].map(([id, name, short_name, family]) => ({ id, name, short_name, family }))
const slots = ['cover_p', 'cover_wide', 'hero', 'logo', 'icon']
const ok = { ok: true }
const config = { config_mode: 'file', config_writable: true }
const defaultScraper = {
  enabled: true, providers: ['steam', 'vndb'], default_mode: 'fill_missing', language: null, fallback_language: null,
}
const libraryCover = id => apiPrefix + '/libraries/' + encodeURIComponent(id) + '/cover'
const gameUrl = id => apiPrefix + '/games/' + encodeURIComponent(id)
const gameAsset = (id, slot) => gameUrl(id) + '/assets/' + slot

function makeUser(id, username, role, display_name = username) {
  return {
    id, username, display_name, role, disabled: false,
    preferences: { theme: 'system' },
    library_access: { mode: 'all', library_ids: [] },
    created_at: timestamp, updated_at: timestamp,
  }
}

function makeGame(id, library_id, title, overflow) {
  const tags = overflow
    ? Array.from({ length: 24 }, (_, i) => '长标签分类 ' + (i + 1))
    : ['冒险', '单人', '独立游戏']
  const size_bytes = overflow ? 987_654_321_098_765 : 2_684_354_560
  const file_count = overflow ? 987_654_321 : 128
  return {
    id, library_id, title, sort_title: title, folder_name: title, version: '1.2.0',
    source_kind: 'directory', size_bytes, file_count, has_metadata: true,
    category_path: ['冒险', '剧情'],
    assets: Object.fromEntries(slots.filter(slot => !overflow || slot !== 'logo')
      .map(slot => [slot, gameAsset(id, slot)])),
    screenshots: [],
    summary: '沿着海岸探索一座废弃的观测站，找回散落的航海日志。',
    download_url: gameUrl(id) + '/download',
    components: [
      { name: 'base', kind: 'base', size_bytes: size_bytes - 8192, file_count: file_count - 2 },
      { name: 'extras', kind: 'extras', size_bytes: 8192, file_count: 2 },
    ],
    launch: { exe: 'bin/game.exe', working_dir: 'bin', args: '' },
    steam: { tags, proton: { tool: null, env: {}, launch_options: '' } },
    external_ids: { steam: '1000' },
  }
}

function makeRom(id, title, platform, rom_format, size_bytes, components = []) {
  return {
    ...makeGame(id, 'lib-rom', title, false),
    source_kind: 'rom', platform, rom_format, size_bytes, components,
    file_count: components.length || 1,
    source_file_name: components.length ? undefined : `${title}.${rom_format}`,
    category_path: [], version: null, external_ids: {},
  }
}

function makePlugin(id, name, allowed_hosts, settings, values) {
  return {
    manifest: {
      api_version: 1, id, name, version: '1.0.0', description: name + ' 游戏元数据',
      author: 'Arcadock', capabilities: ['metadata', 'artwork'], external_id_key: id,
      allowed_hosts, settings,
    },
    source: 'builtin',
    settings: { enabled: true, values },
  }
}

function svgPlaceholder(path) {
  const slot = path.split('/').at(-1)
  let width = 640
  let height = 360
  if (slot === 'cover_p') [width, height] = [240, 360]
  if (slot === 'icon') [width, height] = [80, 80]
  if (slot === 'logo') [width, height] = [400, 96]
  const hue = [...path].reduce((sum, char) => sum + char.charCodeAt(0), 0) % 360
  const fill = slot === 'logo' ? 'fill="none"' : 'fill="hsl(' + hue + ', 38%, 30%)"'
  return '<svg xmlns="http://www.w3.org/2000/svg" width="' + width + '" height="' + height
    + '" viewBox="0 0 100 100" preserveAspectRatio="none"><rect width="100" height="100" '
    + fill + '/><path d="M0 100V82L33 42 50 65 66 51 100 90V100Z" fill="#fff" opacity=".22"/>'
    + '<circle cx="76" cy="28" r="8" fill="#fff" opacity=".5"/></svg>'
}

const image = (route, path) => route.fulfill({
  contentType: 'image/svg+xml', body: svgPlaceholder(path),
})
const error = (route, status, code, message) => route.fulfill({
  status, json: { error: { code, message } },
})
const notFound = (route, message) => error(route, 404, 'NOT_FOUND', message)
const eligibleImages = /\.(?:avif|gif|ico|jpe?g|png|svg|webp)$/i

export async function installMocks(page, preset, baseUrl) {
  const origin = new URL(baseUrl).origin
  const overflow = preset === 'overflow'
  const empty = preset === 'empty'
  const root = overflow ? 'D:/Arcadock/' + 'ExtraordinarilyLongDirectoryName/'.repeat(8) : 'D:/Games'
  const games = new Map()
  const libraries = new Map()
  const jobs = new Map()
  const users = new Map()
  const plugins = [
    makePlugin('steam', 'Steam', ['store.steampowered.com', 'www.steamgriddb.com'], [
      {
        key: 'region', label: '商店区域', type: 'select', default: 'cn', description: null,
        options: [
          { value: 'cn', label: '中国区 (cn)' }, { value: 'hk', label: '港区 (hk)' },
          { value: 'us', label: '美区 (us)' }, { value: 'jp', label: '日区 (jp)' },
        ],
      },
      {
        key: 'steamgriddb_api_key', label: 'SteamGridDB API Key', type: 'secret', default: '',
        description: '用于获取社区高清艺术图', options: [],
      },
    ], { region: 'cn', steamgriddb_api_key: { has_value: false } }),
    makePlugin('vndb', 'VNDB', ['api.vndb.org', 't.vndb.org'], [
      {
        key: 'title_lang', label: '展示标题语言', type: 'select', default: 'zh-Hans', description: null,
        options: [
          { value: 'zh-Hans', label: '简体中文' }, { value: 'zh-Hant', label: '繁體中文' },
          { value: 'ja', label: '日本語' }, { value: 'en', label: 'English' },
        ],
      },
    ], { title_lang: 'zh-Hans' }),
  ]
  let systemSettings = { metadata_language: 'zh-Hans', metadata_fallback_language: 'en' }
  let network = { proxy_url: '', request_timeout_secs: 30 }
  let initialized = preset !== 'uninitialized'
  let user = initialized
    ? preset === 'guest' ? makeUser('user-2', 'player', 'user', '普通玩家') : makeUser('user-1', 'admin', 'admin', '管理员')
    : null
  let nextLibrary = 3
  let nextUser = 3
  let nextJob = 1

  if (initialized) {
    users.set('user-1', makeUser('user-1', 'admin', 'admin', '管理员'))
    users.set('user-2', makeUser('user-2', 'player', 'user', '普通玩家'))
  }

  function libraryRecord(id, { name, slug, paths, scan, scraper, content_type, platform }, existing) {
    return {
      id, name, slug: slug ?? existing?.slug ?? id, scanning: existing?.scanning ?? false, scan: scan ?? existing?.scan ?? { mode: 'auto' },
      scraper: scraper ?? existing?.scraper ?? defaultScraper,
      content_type: content_type ?? existing?.content_type,
      platform: platform === undefined ? existing?.platform : platform,
      paths: paths.map(raw => ({ raw, resolved: raw, exists: false, is_dir: false, readable: false, checked: false, status: 'unknown' })),
      cover_url: existing?.cover_url ?? null,
    }
  }

  function gameList(libraryId) {
    return [...games.values()].filter(game => !libraryId || game.library_id === libraryId)
  }

  function publicLibrary(library) {
    const contents = gameList(library.id)
    return {
      id: library.id, slug: library.slug, name: library.name, path_count: library.paths.length,
      game_count: contents.length, error_count: 0,
      total_size_bytes: contents.reduce((sum, game) => sum + game.size_bytes, 0),
      cover_url: library.cover_url, preview_covers: contents.map(game => game.assets.cover_p).filter(Boolean).slice(0, 3),
      scanning: library.scanning, content_type: library.content_type, platform: library.platform,
      ...(library.scan_progress ? { scan_progress: library.scan_progress } : {}),
    }
  }

  function adminLibraries() {
    return {
      ...config,
      libraries: [...libraries.values()].map(library => ({
        ...publicLibrary(library), ...library,
      })),
    }
  }

  function scanSummary() {
    return {
      library_count: libraries.size, game_count: games.size, scanned_at: timestamp,
      duration_ms: 24, etag: '"verify-catalog"', scan_errors: [],
    }
  }

  function makeJob(libraryId) {
    const items = gameList(libraryId).map(game => ({
      item_id: game.id, item_title: game.title, status: 'succeeded', warnings: [],
    }))
    const job = {
      id: 'job-' + nextJob++, library_id: libraryId, status: 'completed',
      created_at: timestamp, total: items.length, processed: items.length, items,
    }
    jobs.set(job.id, job)
    return job
  }

  function adminUser(account) {
    return { ...account, active_session_count: account.id === user?.id ? 1 : 0 }
  }

  if (!empty) {
    libraries.set('lib-1', libraryRecord('lib-1', { name: '独立游戏', slug: 'indie', paths: [root + '/Indie'] }))
    libraries.set('lib-2', libraryRecord('lib-2', { name: '经典收藏', slug: 'classics', paths: [root + '/Classics'] }))
    libraries.get('lib-2').cover_url = libraryCover('lib-2')
    games.set('game-1', makeGame(
      'game-1', 'lib-1',
      overflow ? 'TheExtraordinarilyLongVoyageAcrossAnUnchartedOcean'.repeat(5) : '潮汐观测站', overflow,
    ))
    games.set('game-2', makeGame('game-2', 'lib-1', '雾中航线', overflow))
    games.set('game-3', makeGame('game-3', 'lib-2', '夜行列车', overflow))
    if (preset === 'default') {
      libraries.set('lib-rom', libraryRecord('lib-rom', {
        name: '多平台 ROM', paths: [root + '/ROM'], content_type: 'rom', platform: null,
        scraper: { ...defaultScraper, providers: ['steam'] },
      }))
      const discComponents = [
        ['星轨纪事.m3u', 'playlist', 64],
        ['星轨纪事 (Disc 1).cue', 'cue', 128],
        ['星轨纪事 (Disc 1).bin', 'disc', 671_088_640],
        ['星轨纪事 (Disc 1) (Track 02).bin', 'track', 20_971_520],
        ['星轨纪事 (Disc 2).cue', 'cue', 128],
        ['星轨纪事 (Disc 2).bin', 'disc', 671_088_640],
      ].map(([name, kind, size_bytes]) => ({ name, kind, size_bytes, file_count: 1 }))
      games.set('rom-switch', makeRom('rom-switch', '云岛远航', 'switch', 'nsp', 7_301_444_403))
      games.set('rom-gba', makeRom('rom-gba', '像素奇旅', 'gba', 'gba', 16_777_216))
      games.set('rom-ps1', makeRom('rom-ps1', '星轨纪事', 'psx', 'm3u',
        discComponents.reduce((sum, component) => sum + component.size_bytes, 0), discComponents))
      games.set('game-archive-1', {
        ...makeGame('game-archive-1', 'lib-1', 'White Album 2', false),
        source_kind: 'archive', archive_format: '7z', source_file_name: 'White Album 2.7z',
        file_count: 1, components: [],
      })
      games.set('game-archive-2', {
        ...makeGame('game-archive-2', 'lib-1', 'Steins Gate', false),
        source_kind: 'archive', archive_format: 'rar', file_count: 2,
        components: [
          { name: 'SteinsGate.part1.rar', kind: 'volume', size_bytes: 2_147_483_648, file_count: 1 },
          { name: 'SteinsGate.part2.rar', kind: 'volume', size_bytes: 536_870_912, file_count: 1 },
        ],
      })
    }
    makeJob('lib-1')
  }

  plugins.find(plugin => plugin.manifest.id === 'vndb').manifest.supported_platforms = ['pc']
  const detectedPlatforms = new Map([...games.values()].map(game => [game.id, game.platform]))

  await page.route(url => url.pathname.startsWith(apiPrefix + '/')
    || eligibleImages.test(url.pathname) || url.origin !== origin, async route => {
    const request = route.request()
    const url = new URL(request.url())
    const path = url.pathname.slice(apiPrefix.length)
    const method = request.method()
    const send = (json, status = 200) => route.fulfill({ status, json })
    const body = () => request.postDataJSON()
    if (url.origin !== origin || !url.pathname.startsWith(apiPrefix + '/')) {
      if (request.resourceType() === 'image' || eligibleImages.test(url.pathname)) {
        return image(route, url.pathname)
      }
      if (!url.pathname.startsWith(apiPrefix + '/')) return route.fallback()
      return notFound(route, 'Mock API is only available on the app origin')
    }

    const findLibrary = (key) => libraries.get(key) ?? [...libraries.values()].find(lib => lib.slug === key) ?? null
    switch (method + ' ' + path) {
      case 'GET /auth/status':
        return send({ initialized, authenticated: user !== null, user })
      case 'POST /auth/setup': {
        const { username, display_name } = body()
        user = makeUser('user-1', username, 'admin', display_name)
        users.set(user.id, user)
        initialized = true
        return send({ user }, 201)
      }
      case 'POST /auth/login': {
        const { username } = body()
        user = [...users.values()].find(account => account.username === username && !account.disabled)
        if (!user) {
          user = null
          return error(route, 401, 'INVALID_CREDENTIALS', 'invalid username or password')
        }
        return send({ user })
      }
      case 'POST /auth/logout':
        user = null
        return send(ok)
    }

    if (!user) return error(route, 401, 'UNAUTHORIZED', 'authentication required')
    if (path.startsWith('/admin/') && user.role !== 'admin') {
      return error(route, 403, 'FORBIDDEN', 'administrator required')
    }

    switch (method + ' ' + path) {
      case 'GET /auth/me': return send({ user })
      case 'GET /meta':
        return send({
          languages: [
            'zh-Hans', 'zh-Hant', 'en', 'ja', 'ko', 'de', 'fr', 'es', 'es-419', 'ru',
            'pt-BR', 'pt', 'it', 'pl', 'tr', 'nl', 'uk', 'th', 'vi', 'id',
          ],
          default_plugins: ['steam', 'vndb'],
          platforms,
          plugins: plugins.map(({ manifest, settings }) => ({
            id: manifest.id,
            name: manifest.name,
            enabled: settings.enabled,
            external_id_key: manifest.external_id_key,
            capabilities: manifest.capabilities,
            supported_platforms: manifest.supported_platforms,
            id_patterns: [],
          })),
        })
      case 'PUT /auth/preferences':
        user = { ...user, preferences: { theme: body().theme } }
        users.set(user.id, user)
        return send({ user })
      case 'PUT /auth/password': return send(ok)
      case 'GET /libraries':
        return send({ libraries: [...libraries.values()].map(publicLibrary) })
      case 'GET /games': {
        const rawLibrary = url.searchParams.get('library')
        const targetLibrary = rawLibrary ? findLibrary(rawLibrary) : null
        if (rawLibrary && !targetLibrary) return notFound(route, 'library not found')
        const category = (url.searchParams.get('category') ?? '').toLowerCase().split('/').filter(Boolean)
        const filtered = gameList(targetLibrary?.id).filter(game =>
          category.every((segment, index) => game.category_path[index]?.toLowerCase() === segment))
        return send({ games: filtered.map(game => {
          const { id, library_id, folder_name, title, version, size_bytes, file_count, has_metadata, assets, category_path, source_kind, archive_format, platform, rom_format } = game
          return { id, library_id, folder_name, title, version, size_bytes, file_count, has_metadata, assets, category_path, source_kind, archive_format, platform, rom_format, tags: game.steam.tags }
        }) })
      }
      case 'GET /admin/overview': {
        const { duration_ms, ...summary } = scanSummary()
        return send({ ...summary, ...config, data_dir: root, legacy_token_configured: false })
      }
      case 'POST /admin/rescan': return send(scanSummary())
      case 'GET /admin/libraries': return send(adminLibraries())
      case 'GET /admin/libraries/health': return send({ libraries: [...libraries.values()].map(library => ({
        id: library.id, paths: library.paths.map(path => ({ ...path, exists: true, is_dir: true, readable: true, checked: true, status: 'online' })),
      })) })
      case 'POST /admin/libraries': {
        const payload = body()
        const id = payload.id || 'lib-' + nextLibrary++
        libraries.set(id, libraryRecord(id, payload))
        return send({ ...adminLibraries(), ...scanSummary() }, 201)
      }
      case 'POST /admin/libraries/scan-preview': {
        const { paths, scan, content_type, platform } = body()
        if (content_type === 'rom') {
          const items = paths.length ? gameList('lib-rom')
            .filter(game => !platform || game.platform === platform)
            .map(game => ({
              relative_path: game.source_file_name ?? game.components[0].name,
              folder_name: game.folder_name, category_path: game.category_path,
              source_kind: game.source_kind, platform: game.platform,
              matched_by: game.components.length ? 'rom_multidisc' : 'rom_file',
            })) : []
          return send({ items, total_games: items.length, ignored_count: 0, truncated: false, duration_ms: 12, errors: [] })
        }
        const includeArchives = scan?.include_archives !== false
        const items = paths.length ? gameList()
          .filter(game => game.source_kind !== 'rom' && (includeArchives || game.source_kind !== 'archive'))
          .map(game => {
            const { category_path, folder_name, source_kind, source_file_name } = game
            const relativeName = source_file_name ?? (source_kind === 'archive' ? game.components[0].name : folder_name)
            const matched_by = source_kind === 'archive'
              ? (source_file_name ? 'archive_file' : 'archive_volume')
              : (preset === 'default' ? 'leaf_dir' : 'component_dir:base')
            return { relative_path: [...category_path, relativeName].join('/'), folder_name, category_path, source_kind, matched_by }
          }) : []
        if (paths.length && includeArchives && preset === 'default') {
          items.push({
            relative_path: '归档收藏/秋日故事', folder_name: '秋日故事', category_path: ['归档收藏'],
            source_kind: 'archive', matched_by: 'wrapped_archive',
          })
        }
        return send({ items, total_games: items.length, ignored_count: 0, truncated: false, duration_ms: 12, errors: [] })
      }
      case 'GET /admin/fs/dirs': {
        const current = url.searchParams.get('path') || null
        const parent = current && current.includes('/') ? current.slice(0, current.lastIndexOf('/')) : null
        const paths = current ? [current + '/Indie', current + '/Classics'] : [root]
        return send({
          current, parent,
          entries: paths.map(path => ({ name: path.split('/').filter(Boolean).at(-1), path, readable: true })),
        })
      }
      case 'GET /admin/users':
        return send({ users: [...users.values()].map(adminUser) })
      case 'POST /admin/users': {
        const { username, role, display_name, disabled = false, library_access } = body()
        const account = { ...makeUser('user-' + nextUser++, username, role, display_name), disabled, library_access }
        users.set(account.id, account)
        return send({ user: adminUser(account) }, 201)
      }
      case 'GET /admin/settings': return send(systemSettings)
      case 'PUT /admin/settings': {
        const { metadata_language, metadata_fallback_language } = body()
        systemSettings = {
          metadata_language,
          metadata_fallback_language: metadata_fallback_language === metadata_language ? '' : metadata_fallback_language,
        }
        return send(systemSettings)
      }
      case 'GET /admin/plugins': return send({ plugins, errors: [], network })
      case 'POST /admin/plugins/reload': return send({ plugins, errors: [] })
      case 'PUT /admin/plugins/settings': {
        const { proxy_url = network.proxy_url, request_timeout_secs = network.request_timeout_secs } = body()
        network = { proxy_url, request_timeout_secs }
        return send({ network })
      }
      case 'GET /admin/scrape/jobs':
        return send({ jobs: [...jobs.values()].map(({ items, ...job }) => job).reverse() })
    }

    const member = path.match(/^\/(games|libraries|admin\/(?:games|libraries|plugins|users|scrape\/jobs))\/([^/]+)(\/.*)?$/)
    if (!member) return notFound(route, 'Unmocked API: ' + method + ' ' + path)
    const [, collection, rawId, action = ''] = member
    const id = decodeURIComponent(rawId)
    const game = games.get(id)
    const library = findLibrary(id)
    const assetSlot = action.startsWith('/assets/') ? action.slice('/assets/'.length) : null

    switch (collection) {
      case 'games':
        if (!game) return notFound(route, 'game not found')
        if (method === 'GET' && !action) return send(game)
        if (method === 'GET' && assetSlot && Object.hasOwn(game.assets, assetSlot)) return image(route, path)
        if (method === 'GET' && action === '/download') {
          if (game.source_kind === 'rom') {
            const component = url.searchParams.get('component')
            const filename = game.components.length
              ? game.components.find(item => item.name === component)?.name
              : game.source_file_name
            if (!filename) return error(route, 400, 'BAD_REQUEST', 'ROM component required')
            return route.fulfill({
              contentType: 'application/octet-stream',
              headers: { 'content-disposition': "attachment; filename*=UTF-8''" + encodeURIComponent(filename) },
              body: Buffer.from('Mock ROM download'),
            })
          }
          const zip = Buffer.alloc(22)
          zip.writeUInt32LE(0x06054b50)
          return route.fulfill({
            contentType: 'application/zip', headers: { 'content-disposition': 'attachment; filename="game.zip"' }, body: zip,
          })
        }
        break
      case 'libraries':
        if (method === 'GET' && action === '/cover' && library?.cover_url) return image(route, path)
        break
      case 'admin/libraries':
        if (!library) return notFound(route, 'library not found')
        if (method === 'PUT' && !action) {
          libraries.set(library.id, libraryRecord(library.id, body(), library))
          return send({ ...adminLibraries(), ...scanSummary() })
        }
        if (method === 'DELETE' && !action) {
          libraries.delete(library.id)
          for (const game of gameList(library.id)) games.delete(game.id)
          return send({ ...adminLibraries(), ...scanSummary() })
        }
        if (action === '/cover' && (method === 'PUT' || method === 'DELETE')) {
          library.cover_url = method === 'PUT' ? libraryCover(library.id) : null
          return send({ cover_url: library.cover_url })
        }
        if (method === 'POST' && action === '/rescan') {
          library.scanning = true
          library.scan_progress = { processed: 1, total: 2, current_item: '潮汐观测站' }
          const job = makeJob(library.id)
          job.status = 'running'
          job.processed = 1
          return send({ accepted: true, library_id: library.id, mode: body().mode, scanning: true, scrape_job_id: job.id }, 202)
        }
        if (method === 'POST' && action === '/scan/cancel') {
          library.scanning = false
          library.scan_progress = null
          return send({ library_id: library.id, scanning: false, cancelling: false })
        }
        if (method === 'POST' && action === '/scrape') return send({ job: makeJob(library.id) })
        break
      case 'admin/users': {
        const account = users.get(id)
        if (!account) return error(route, 404, 'USER_NOT_FOUND', 'user not found')
        if (method === 'PUT' && !action) {
          const updated = { ...account, ...body() }
          users.set(id, updated)
          if (user.id === id) user = updated
          return send({ user: adminUser(updated) })
        }
        if (method === 'DELETE' && !action) {
          users.delete(id)
          return send(ok)
        }
        if (method === 'POST' && action === '/reset-password') return send(ok)
        break
      }
      case 'admin/plugins': {
        const plugin = plugins.find(plugin => plugin.manifest.id === id)
        if (!plugin) return notFound(route, 'plugin not found')
        if (method === 'PUT' && !action) {
          const { enabled = plugin.settings.enabled, values = {} } = body()
          const publicValues = Object.fromEntries(Object.entries(values).map(([key, value]) => [
            key, plugin.manifest.settings.some(field => field.key === key && field.type === 'secret')
              ? { has_value: Boolean(value) } : value,
          ]))
          plugin.settings = { enabled, values: { ...plugin.settings.values, ...publicValues } }
          return send({ settings: plugin.settings })
        }
        if (method === 'POST' && action === '/test') return send({ ok: true, message: '连接成功', duration_ms: 42 })
        break
      }
      case 'admin/scrape/jobs': {
        const job = jobs.get(id)
        if (!job) return notFound(route, 'scrape job not found')
        if (method === 'GET' && !action) return send({ job })
        if (method === 'POST' && action === '/cancel') {
          job.status = 'cancelled'
          return send({ job })
        }
        break
      }
      case 'admin/games':
        if (!game) return notFound(route, 'game not found')
        if (method === 'GET' && action === '/executables') {
          const isRom = game.source_kind === 'rom' || (game.platform && game.platform !== 'pc')
          return send({ executables: isRom ? [] : [{ path: 'bin/game.exe', working_dir: 'bin' }] })
        }
        if (method === 'PUT' && action === '/meta') {
          const { platform, ...meta } = body()
          if (platform !== undefined) {
            game.platform_override = platform || undefined
            game.platform = game.platform_override ?? detectedPlatforms.get(id)
          }
          Object.assign(game, meta, {
            title: meta.title ?? game.folder_name, sort_title: meta.sort_title ?? meta.title ?? game.folder_name,
          })
          return send(game)
        }
        if (assetSlot && slots.includes(assetSlot) && (method === 'PUT' || method === 'DELETE')) {
          if (method === 'PUT') game.assets[assetSlot] = gameAsset(id, assetSlot)
          else delete game.assets[assetSlot]
          return send({ assets: game.assets })
        }
        if (method === 'POST' && action === '/scrape/search') {
          const { query = game.title, plugin_id = 'steam' } = body()
          const plugin = plugins.find(plugin => plugin.manifest.id === plugin_id)
          if (!plugin) return notFound(route, 'plugin not found')
          const candidateId = plugin_id === 'vndb' ? 'v1000' : '1000'
          return send({
            query,
            candidates: [{
              id: candidateId, title: game.title, plugin_id, plugin_name: plugin.manifest.name,
              subtitle: '示例搜索结果', thumb_url: game.assets.cover_p ?? null, year: '2025',
              confidence: 0.95, is_current: game.external_ids[plugin.manifest.external_id_key] === candidateId,
            }],
            errors: [],
          })
        }
        if (method === 'POST' && (action === '/scrape/apply' || action === '/scrape/auto')) {
          const { plugin_id = 'steam', external_id = plugin_id === 'vndb' ? 'v1000' : '1000' } = body()
          const plugin = plugins.find(plugin => plugin.manifest.id === plugin_id)
          if (!plugin) return notFound(route, 'plugin not found')
          game.external_ids[plugin.manifest.external_id_key] = external_id
          if (action === '/scrape/apply') {
            return send({ game, updated_fields: ['external_ids'], updated_assets: [], warnings: [] })
          }
          return send({ status: 'succeeded', plugin_id, matched_id: external_id, game, warnings: [] })
        }
        break
    }
    return notFound(route, 'Unmocked API: ' + method + ' ' + path)
  })
}
