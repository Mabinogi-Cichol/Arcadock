local M = {}
local store = "https://store.steampowered.com/api/"
local sgdb = "https://www.steamgriddb.com/api/v2/"

local store_languages = {
  ["zh-Hans"] = "schinese",
  ["zh-Hant"] = "tchinese",
  en = "english",
  ja = "japanese",
  ko = "koreana",
  de = "german",
  fr = "french",
  es = "spanish",
  ["es-419"] = "latam",
  ru = "russian",
  ["pt-BR"] = "brazilian",
  pt = "portuguese",
  it = "italian",
  pl = "polish",
  tr = "turkish",
  nl = "dutch",
  uk = "ukrainian",
  th = "thai",
  vi = "vietnamese",
  id = "indonesian",
}

local function store_request(ctx, endpoint, query, timeout, language, allow_error)
  language = language or ctx.language
  query.l, query.cc = store_languages[language] or language, ctx.settings.region
  return arcadock.http.get(store .. endpoint, { query = query, timeout_secs = timeout, allow_error = allow_error })
end

local function store_json(response)
  if response.status ~= 200 then
    error("Steam Store HTTP " .. response.status)
  end
  return arcadock.json.decode(response.body)
end

local function appdetails(ctx, id, timeout, language)
  local response = store_request(ctx, "appdetails", { appids = id }, timeout, language, language ~= nil)
  local result
  if language then
    if response.status ~= 200 then return end
    result = arcadock.json.decode(response.body, true)
  else
    result = store_json(response)
  end
  local entry = type(result) == "table" and result[id]
  if type(entry) == "table" and entry.success == true and type(entry.data) == "table" then
    return entry.data
  end
end

local function nonempty(value)
  return type(value) == "string" and value:match("%S") and value or nil
end

local function localized_details(ctx, id, timeout, want_summary)
  local data = appdetails(ctx, id, timeout and ctx.fallback_language and 18 or timeout)
  local summary = data and (nonempty(data.short_description) or nonempty(data.about_the_game))
  if ctx.fallback_language and (not data or not nonempty(data.name)
      or (want_summary and (not nonempty(data.short_description) or not nonempty(data.about_the_game)))) then
    local fallback = appdetails(ctx, id, timeout and 6 or nil, ctx.fallback_language)
    if fallback then
      data = data or {}
      for _, field in ipairs({ "name", "short_description", "about_the_game" }) do
        if not nonempty(data[field]) then data[field] = nonempty(fallback[field]) end
      end
    end
  end
  return data, summary or (data and (nonempty(data.short_description) or nonempty(data.about_the_game)))
end

local function keyword_search(ctx, query)
  return store_request(ctx, "storesearch/", { term = query })
end

local function search_poster(id)
  return "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/" .. id .. "/library_600x900.jpg"
end

function M.search(ctx, query)
  local id = query:lower():match("^appid%s*[:=]%s*(%d+)$") or ctx.external_ids.steam
  if id then
    local data = localized_details(ctx, id)
    return data and nonempty(data.name) and {{ id = id, title = data.name, thumb_url = search_poster(id), confidence = 1 }} or {}
  end
  local results = {}
  local items = store_json(keyword_search(ctx, query)).items
  for _, row in ipairs(type(items) == "table" and items or {}) do
    if row.type == "app" then
      local id = tostring(row.id)
      results[#results + 1] = { id = id, title = row.name, thumb_url = search_poster(id) }
      if #results == 10 then break end
    end
  end
  return results
end

local function grid_key(ctx)
  local key = ctx.settings.steamgriddb_api_key
  if type(key) == "string" and key ~= "" then return key end
end

local function grid_request(key, path, query)
  local response = arcadock.http.get(sgdb .. path, {
    headers = { Authorization = "Bearer " .. key },
    query = query,
    allow_error = true,
    timeout_secs = 3,
  })
  if response.status == 200 then
    local value = arcadock.json.decode(response.body, true)
    if type(value) == "table" and value.success == true and type(value.data) == "table" then
      return value.data
    end
  end
  local reason = response.error or ("HTTP " .. response.status .. " 或无效响应")
  arcadock.log.warn("SteamGridDB " .. path .. " 请求失败：" .. reason)
  return nil, reason
end

local function steam_artwork(data, id)
  local cdn = "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/" .. id .. "/"
  local header = cdn .. "header.jpg"
  local wide = { header }
  if type(data.header_image) == "string" and data.header_image ~= "" and data.header_image ~= header then
    table.insert(wide, 1, data.header_image)
  end
  return {
    cover_p = { cdn .. "library_600x900_2x.jpg", cdn .. "library_600x900.jpg" },
    cover_wide = wide,
    hero = { cdn .. "library_hero.jpg" },
    logo = { cdn .. "logo.png" },
  }
end

local grid_slots = {
  { "cover_p", "grids", "600x900" },
  { "cover_wide", "grids", "920x430,460x215" },
  { "hero", "heroes" },
  { "logo", "logos" },
  { "icon", "icons" },
}

local function enhance_artwork(key, id, assets, slots)
  local game = grid_request(key, "games/steam/" .. id)
  if not game then return end
  local grid_id = tostring(game.id)
  if not grid_id:match("^%d+$") then
    arcadock.log.warn("SteamGridDB 返回无效的游戏 ID")
    return
  end
  for _, entry in ipairs(grid_slots) do
    local slot, kind, dimensions = table.unpack(entry)
    if slots[slot] then
      local images = grid_request(key, kind .. "/game/" .. grid_id, { dimensions = dimensions })
      local best
      for _, image in ipairs(images or {}) do
        if type(image) == "table" and type(image.url) == "string" and image.url ~= ""
            and (not best or (tonumber(image.score) or 0) > (tonumber(best.score) or 0)) then
          best = image
        end
      end
      if best then
        assets[slot] = assets[slot] or {}
        table.insert(assets[slot], 1, best.url)
      end
    end
  end
end

function M.fetch(ctx, req)
  if not req.id:match("^%d+$") then error("无效的 Steam AppID") end
  local key = req.want_artwork and grid_key(ctx)
  -- Reserve time for the six optional requests within the host's hook deadline.
  local data, summary = localized_details(ctx, req.id, key and 24 or nil, true)
  if not data then error("Steam Store 未找到该 AppID") end
  local tags, seen = {}, {}
  for _, field in ipairs({ "genres", "categories" }) do
    local group = data[field]
    for _, item in ipairs(type(group) == "table" and group or {}) do
      local tag = item.description
      if type(tag) == "string" and tag ~= "" and not seen[tag] then
        seen[tag] = true
        tags[#tags + 1] = tag
      end
    end
  end
  if summary then summary = arcadock.html.strip_tags(summary) end
  local result = {
    external_id = req.id,
    metadata = {
      title = nonempty(data.name),
      summary = summary,
      tags = #tags > 0 and tags or nil,
      developers = type(data.developers) == "table" and #data.developers > 0 and data.developers or nil,
      publishers = type(data.publishers) == "table" and #data.publishers > 0 and data.publishers or nil,
      release_date = type(data.release_date) == "table" and nonempty(data.release_date.date) or nil,
    },
  }
  if req.want_artwork then
    local slots, assets = {}, steam_artwork(data, req.id)
    for _, slot in ipairs(req.slots) do slots[slot] = true end
    for slot in pairs(assets) do
      if not slots[slot] then assets[slot] = nil end
    end
    if key then enhance_artwork(key, req.id, assets, slots) end
    if next(assets) then result.assets = assets end
  end
  return result
end

function M.test(ctx)
  local key = grid_key(ctx)
  local grid_ok, reason
  if key then
    local data
    data, reason = grid_request(key, "games/steam/440")
    grid_ok = data ~= nil
  end
  local response = keyword_search(ctx, "Steam")
  local ok = response.status == 200
  local message = ok and "Steam Store 连接正常" or ("Steam Store HTTP " .. response.status)
  if key then
    message = message .. (grid_ok and "，SteamGridDB API Key 有效" or ("，SteamGridDB 校验失败：" .. reason))
    ok = ok and grid_ok
  end
  return { ok = ok, message = message }
end

return M
