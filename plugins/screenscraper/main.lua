local M = {}
local api = "https://api.screenscraper.fr/api2/"

local platforms = {
  switch = 225, wiiu = 18, wii = 16, gc = 13, ["3ds"] = 17, nds = 15,
  gba = 12, gbc = 10, gb = 9, n64 = 14, snes = 4, nes = 3,
  ps3 = 59, ps2 = 58, psx = 57, psp = 61, psvita = 62, dreamcast = 23, saturn = 22,
  megadrive = 1, mastersystem = 2, gamegear = 21, pcengine = 31, neogeo = 142,
  xbox360 = 33, xbox = 32, atari2600 = 26, wonderswan = 45, ngp = 25, arcade = 75,
}

local languages = {
  ["zh-Hans"] = { "zh", "cn", "jp", "en", "us", "ss", "wor", "eu" },
  ["zh-Hant"] = { "zh", "tw", "hk", "cn", "jp", "en", "us", "ss", "wor", "eu" },
  ja = { "jp", "en", "us", "ss", "wor", "eu" },
}
local default_language = { "en", "us", "wor", "eu", "jp", "ss" }
local original_regions = { "jp", "ss" }

local function fields(value)
  return type(value) == "table" and value or {}
end

local function nonempty(value)
  return type(value) == "string" and value:match("%S") and value or nil
end

local function credential(value)
  return nonempty(value) and value:match("^%s*(.-)%s*$")
end

local function query_params(ctx)
  local dev_id = credential(ctx.settings.dev_id)
  local dev_password = credential(ctx.settings.dev_password)
  if not dev_id or not dev_password then return nil end
  local query = { devid = dev_id, devpassword = dev_password, softname = "Arcadock", output = "json" }
  local user_id = credential(ctx.settings.user_id)
  local user_password = credential(ctx.settings.user_password)
  if user_id and user_password then
    query.ssid, query.sspassword = user_id, user_password
  end
  return query
end

local function request(endpoint, query)
  return arcadock.http.get(api .. endpoint, { query = query, allow_error = true })
end

local function game_data(ctx, endpoint, params, allow_miss)
  local query = query_params(ctx)
  if not query then
    error("未配置 ScreenScraper 所需的 devid / devpassword，请前往插件设置页填写后重试")
  end
  for key, value in pairs(params) do query[key] = value end
  local response = request(endpoint, query)
  if allow_miss and response.status == 404 then return {} end
  if response.status ~= 200 then error("ScreenScraper 请求失败，HTTP " .. response.status) end
  local data = arcadock.json.decode(response.body, true)
  if type(data) ~= "table" then error("ScreenScraper 响应格式无效") end
  return fields(data.response)
end

local function pick_localized(list, langs, key_field, val_field)
  local first, by_language = nil, {}
  for _, entry in ipairs(fields(list)) do
    local key, value = fields(entry)[key_field], nonempty(fields(entry)[val_field])
    if value then
      first = first or value
      if type(key) == "string" then by_language[key] = by_language[key] or value end
    end
  end
  for _, lang in ipairs(langs) do
    local value = by_language[lang]
    if lang == "jp" and key_field == "langue" then value = value or by_language.ja end
    if value then return value, first end
  end
  return nil, first
end

local function game_title(jeu, langs)
  local title, first = pick_localized(jeu.noms, langs, "region", "text")
  return title or first
end

local function media_url(medias, langs, kind)
  local entries = {}
  for _, media in ipairs(fields(medias)) do
    if fields(media).type == kind then entries[#entries + 1] = media end
  end
  local url, first = pick_localized(entries, langs, "region", "url")
  return url or first
end

local function parse_medias(medias, langs, slots)
  local assets = {}
  for _, slot in ipairs(slots) do
    local url
    if slot == "cover_p" then
      url = media_url(medias, langs, "box-2D")
    elseif slot == "hero" then
      url = media_url(medias, langs, "fanart")
    elseif slot == "logo" then
      url = media_url(medias, langs, "wheel-hd") or media_url(medias, langs, "wheel")
    elseif slot == "screenshots" then
      local screenshots, seen = {}, {}
      for _, media in ipairs(fields(medias)) do
        media = fields(media)
        local screenshot = nonempty(media.url)
        if (media.type == "ss" or media.type == "sstitle") and screenshot and not seen[screenshot] then
          screenshots[#screenshots + 1] = screenshot
          seen[screenshot] = true
          if #screenshots == 16 then break end
        end
      end
      if #screenshots > 0 then assets.screenshots = screenshots end
    end
    if url then assets[slot] = { url } end
  end
  return next(assets) and assets or nil
end

local function parse_game_metadata(jeu, langs)
  local tags, seen = {}, {}
  for _, genre in ipairs(fields(jeu.genres)) do
    local name = pick_localized(fields(genre).noms, langs, "langue", "text")
    if name and not seen[name] then
      tags[#tags + 1] = name
      seen[name] = true
    end
  end
  local date, first_date = pick_localized(jeu.dates, langs, "region", "text")
  local developer = nonempty(fields(jeu.developpeur).text)
  local publisher = nonempty(fields(jeu.editeur).text)
  return {
    title = game_title(jeu, langs),
    original_title = pick_localized(jeu.noms, original_regions, "region", "text"),
    summary = pick_localized(jeu.synopsis, langs, "langue", "text"),
    release_date = date or first_date,
    developers = developer and { developer } or nil,
    publishers = publisher and { publisher } or nil,
    tags = tags,
  }
end

local function candidate(jeu, langs, confidence)
  jeu = fields(jeu)
  local id = tostring(jeu.id):match("^%d+$")
  local title = game_title(jeu, langs)
  if not id or not title then return nil end
  return { id = id, title = title, thumb_url = media_url(jeu.medias, langs, "box-2D"), confidence = confidence }
end

function M.search(ctx, query)
  local langs = languages[ctx.language] or default_language
  local saved = ctx.external_ids.screenscraper
  local id = query:lower():match("^ss[:=](%d+)$") or (saved and saved:match("^%d+$"))
  if id then
    local data = game_data(ctx, "jeuInfos.php", { gameid = id }, true)
    return { candidate(data.jeu, langs, 1) }
  end

  local system = platforms[ctx.platform]
  local rom = ctx.rom_file
  if rom and rom.crc32:match("^%x%x%x%x%x%x%x%x$") and rom.file_size > 0 then
    local data = game_data(ctx, "jeuInfos.php", {
      crc = rom.crc32, romtaille = rom.file_size, romnom = rom.file_name, romtype = "rom", systemeid = system,
    }, true)
    local match = candidate(data.jeu, langs, 1)
    if match then return { match } end
  end

  local data = game_data(ctx, "jeuRecherche.php", { recherche = query, systemeid = system })
  local results = {}
  for _, jeu in ipairs(fields(data.jeux)) do
    local match = candidate(jeu, langs)
    if match then
      results[#results + 1] = match
      if #results == 10 then break end
    end
  end
  return results
end

function M.fetch(ctx, req)
  if not req.id:match("^%d+$") then error("无效的 ScreenScraper ID") end
  local langs = languages[ctx.language] or default_language
  local jeu = game_data(ctx, "jeuInfos.php", { gameid = req.id }, true).jeu
  if type(jeu) ~= "table" or not tostring(jeu.id):match("^%d+$") then
    error("未找到对应的 ScreenScraper 游戏")
  end
  return {
    external_id = tostring(jeu.id),
    metadata = parse_game_metadata(jeu, langs),
    assets = req.want_artwork and parse_medias(jeu.medias, langs, req.slots) or nil,
  }
end

function M.test(ctx)
  local query = query_params(ctx)
  if not query then
    return { ok = false, message = "未配置 ScreenScraper devid 或 devpassword，请填写后重试。" }
  end
  local response = request("ssuserInfos.php", query)
  if response.status == 200 then
    return { ok = true, message = "ScreenScraper 连接与凭据校验正常" }
  end
  return { ok = false, message = "ScreenScraper 连接或凭据校验失败，HTTP " .. response.status }
end

return M
