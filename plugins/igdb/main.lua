local M = {}

local platforms = {
  pc = 6, dos = 13, switch = 130, wiiu = 41, wii = 5, gc = 21,
  ["3ds"] = 37, nds = 20, gba = 24, gbc = 22, gb = 33, n64 = 4, snes = 19, nes = 18,
  ps3 = 9, ps2 = 8, psx = 7, psp = 38, psvita = 46, dreamcast = 23, saturn = 32,
  megadrive = 29, mastersystem = 64, sms = 64, gamegear = 35, pcengine = 86, pce = 86,
  neogeo = 80, xbox360 = 12, xbox = 11, atari2600 = 59, wonderswan = 57, ngp = 119, arcade = 52,
}

local regions = {
  ["zh-Hans"] = { 6, 7, 5, 8 }, ["zh-Hant"] = { 7, 6, 5, 8 },
  ja = { 5, 7, 8 }, en = { 2, 1, 8 },
}
local default_regions = { 8, 2, 1 }

local search_fields = "fields name, first_release_date, cover.image_id, alternative_names.name, "
  .. "game_localizations.name, game_localizations.region, game_localizations.cover.image_id, "
  .. "involved_companies.company.name, involved_companies.developer, involved_companies.publisher"
local fetch_fields = search_fields
  .. ", summary, storyline, genres.name, themes.name, artworks.image_id, screenshots.image_id"

local function fields(value)
  return type(value) == "table" and value or {}
end

local function nonempty(value)
  return type(value) == "string" and value:match("%S") and value or nil
end

local function credentials(ctx)
  local client_id = nonempty(ctx.settings.client_id)
  local client_secret = nonempty(ctx.settings.client_secret)
  if client_id and client_secret then
    return client_id:match("^%s*(.-)%s*$"), client_secret:match("^%s*(.-)%s*$")
  end
end

local function http_error(service, status)
  if status == 0 then return service .. " 请求失败，请检查网络连接" end
  return service .. " HTTP " .. status
end

local function access_token(client_id, client_secret, refresh)
  local cache_key = "twitch_oauth_token:" .. client_id
  if not refresh then
    local cached = arcadock.cache.get(cache_key)
    if cached then return cached end
  end

  local encode = arcadock.encoding.percent_encode
  local response = arcadock.http.post("https://id.twitch.tv/oauth2/token", {
    headers = { ["Content-Type"] = "application/x-www-form-urlencoded" },
    body = "client_id=" .. encode(client_id) .. "&client_secret=" .. encode(client_secret)
      .. "&grant_type=client_credentials",
    allow_error = true,
  })
  if response.status ~= 200 then return nil, http_error("Twitch OAuth2", response.status) end

  local data = fields(arcadock.json.decode(response.body, true))
  local token, expires_in = nonempty(data.access_token), math.tointeger(data.expires_in)
  if not token or not expires_in or expires_in <= 0 then
    return nil, "Twitch OAuth2 响应缺少有效的 access_token 或 expires_in"
  end
  arcadock.cache.set(cache_key, token, math.max(60, math.min(expires_in - 300, 86400)))
  return token
end

local function games(client_id, client_secret, query, refresh)
  local token, reason = access_token(client_id, client_secret, refresh)
  if not token then return nil, reason end
  local response = arcadock.http.post("https://api.igdb.com/v4/games", {
    headers = { ["Client-ID"] = client_id, Authorization = "Bearer " .. token, ["Content-Type"] = "text/plain" },
    body = query,
    allow_error = true,
  })
  if response.status ~= 200 then return nil, http_error("IGDB", response.status) end
  return response
end

local function query_games(ctx, query)
  local client_id, client_secret = credentials(ctx)
  if not client_id then
    error("未配置 IGDB 所需的 Twitch Client ID / Client Secret，请前往插件设置页填写后重试")
  end
  local response, reason = games(client_id, client_secret, query)
  if not response then error(reason) end
  local rows = arcadock.json.decode(response.body, true)
  if type(rows) ~= "table" then error("IGDB 游戏查询响应格式无效") end
  return rows
end

local function image_url(size, image)
  local id = nonempty(fields(image).image_id)
  if id then return "https://images.igdb.com/igdb/image/upload/" .. size .. "/" .. id .. ".jpg" end
end

local function localized(row, language)
  local title, cover
  for _, region in ipairs(regions[language] or default_regions) do
    for _, entry in ipairs(fields(row.game_localizations)) do
      if fields(entry).region == region then
        title = title or nonempty(entry.name)
        cover = cover or image_url("t_cover_big", entry.cover)
      end
    end
    if title and cover then break end
  end
  return title or row.name, cover or image_url("t_cover_big", row.cover)
end

local function add_unique(list, seen, name)
  if name and not seen[name] then
    list[#list + 1] = name
    seen[name] = true
  end
end

local function companies(row)
  local developers, publishers, seen_dev, seen_pub = {}, {}, {}, {}
  for _, entry in ipairs(fields(row.involved_companies)) do
    entry = fields(entry)
    local name = nonempty(fields(entry.company).name)
    if entry.developer == true then add_unique(developers, seen_dev, name) end
    if entry.publisher == true then add_unique(publishers, seen_pub, name) end
  end
  return developers, publishers
end

local function release_date(timestamp)
  if type(timestamp) ~= "number" then return end
  -- Howard Hinnant's civil_from_days, with Lua floor division for pre-epoch dates.
  local days = timestamp // 86400 + 719468
  local era = days // 146097
  local doe = days - era * 146097
  local yoe = (doe - doe // 1460 + doe // 36524 - doe // 146096) // 365
  local year = yoe + era * 400
  local doy = doe - (365 * yoe + yoe // 4 - yoe // 100)
  local mp = (5 * doy + 2) // 153
  local day = doy - (153 * mp + 2) // 5 + 1
  local month = mp + (mp < 10 and 3 or -9)
  if month <= 2 then year = year + 1 end
  return string.format("%04d-%02d-%02d", year, month, day)
end

function M.search(ctx, query)
  local saved = nonempty(ctx.external_ids.igdb)
  local id = query:lower():match("^igdb[:=](%d+)$") or (saved and saved:match("^%d+$"))
  local filter
  if id then
    filter = "where id = " .. id .. "; "
  else
    filter = "search " .. arcadock.json.encode(query) .. "; "
    local platform = platforms[ctx.platform]
    if platform then filter = filter .. "where platforms = (" .. platform .. "); " end
  end

  local results = {}
  for _, row in ipairs(query_games(ctx, search_fields .. "; " .. filter .. "limit 10;")) do
    local title, cover = localized(row, ctx.language)
    local aliases, seen = {}, { [title] = true }
    add_unique(aliases, seen, nonempty(row.name))
    for _, alternative in ipairs(fields(row.alternative_names)) do
      add_unique(aliases, seen, nonempty(fields(alternative).name))
    end
    local developers, publishers = companies(row)
    local date = release_date(row.first_release_date)
    results[#results + 1] = {
      id = tostring(row.id), title = title, aliases = aliases, thumb_url = cover,
      developers = developers, publishers = publishers, year = date and date:sub(1, 4),
      confidence = id and 1 or nil,
    }
  end
  return results
end

local function image_urls(images, size, limit)
  local urls = {}
  for _, image in ipairs(fields(images)) do
    local url = image_url(size, image)
    if url then
      urls[#urls + 1] = url
      if #urls == limit then break end
    end
  end
  if #urls > 0 then return urls end
end

function M.fetch(ctx, req)
  if not req.id:match("^%d+$") then error("无效的 IGDB ID") end
  local row = query_games(ctx, fetch_fields .. "; where id = " .. req.id .. "; limit 1;")[1]
  if not row then error("未找到对应的 IGDB 游戏") end
  local title, cover = localized(row, ctx.language)
  local developers, publishers = companies(row)
  local tags, seen = {}, {}
  for _, entries in ipairs({ fields(row.genres), fields(row.themes) }) do
    for _, entry in ipairs(entries) do add_unique(tags, seen, nonempty(fields(entry).name)) end
  end

  local assets = {}
  if req.want_artwork then
    for _, slot in ipairs(req.slots) do
      if slot == "cover_p" and cover then
        assets.cover_p = { cover }
      elseif slot == "hero" then
        assets.hero = image_urls(row.artworks, "t_1080p")
      elseif slot == "screenshots" then
        assets.screenshots = image_urls(row.screenshots, "t_screenshot_big", 16)
      end
    end
  end
  return {
    external_id = req.id,
    metadata = {
      title = title, original_title = row.name, summary = nonempty(row.summary) or nonempty(row.storyline),
      developers = developers, publishers = publishers, tags = tags,
      release_date = release_date(row.first_release_date),
    },
    assets = next(assets) and assets or nil,
  }
end

function M.test(ctx)
  local client_id, client_secret = credentials(ctx)
  if not client_id then
    return { ok = false, message = "未配置 Twitch Client ID 或 Client Secret，请填写后重试。" }
  end
  -- Validate the supplied secret even when a token for this client is cached.
  local response, reason = games(client_id, client_secret, "fields id; limit 1;", true)
  if not response then return { ok = false, message = reason } end
  return { ok = true, message = "IGDB 连接与 Twitch 凭据校验正常" }
end

return M
