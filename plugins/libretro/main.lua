local M = {}
local systems = {
  gba = "Nintendo - Game Boy Advance",
  gbc = "Nintendo - Game Boy Color",
  gb = "Nintendo - Game Boy",
  nes = "Nintendo - Nintendo Entertainment System",
  snes = "Nintendo - Super Nintendo Entertainment System",
  n64 = "Nintendo - Nintendo 64",
  gc = "Nintendo - GameCube",
  wii = "Nintendo - Wii",
  nds = "Nintendo - Nintendo DS",
  ["3ds"] = "Nintendo - Nintendo 3DS",
  psx = "Sony - PlayStation",
  ps2 = "Sony - PlayStation 2",
  ps3 = "Sony - PlayStation 3",
  psp = "Sony - PlayStation Portable",
  psvita = "Sony - PlayStation Vita",
  megadrive = "Sega - Mega Drive - Genesis",
  mastersystem = "Sega - Master System - Mark III",
  gamegear = "Sega - Game Gear",
  saturn = "Sega - Saturn",
  dreamcast = "Sega - Dreamcast",
  pcengine = "NEC - PC Engine - TurboGrafx 16",
  neogeo = "SNK - Neo Geo",
  wonderswan = "Bandai - WonderSwan",
  ngp = "SNK - Neo Geo Pocket",
  atari2600 = "Atari - 2600",
  arcade = "MAME",
}
local regions = {
  zh = { "China", "Taiwan", "Hong Kong", "Asia", "Japan", "USA", "World", "Europe" },
  jp = { "Japan", "Asia", "USA", "World", "Europe" },
  eu = { "Europe", "World", "USA", "Japan" },
  us = { "USA", "World", "Europe", "Japan" },
}
local language_regions = { ["zh-Hans"] = "zh", ["zh-Hant"] = "zh", ja = "jp" }

local function encode_segment(segment)
  return arcadock.encoding.percent_encode(segment)
end

local function build_url(system, folder, encoded_filename)
  return "https://thumbnails.libretro.com/" .. encode_segment(system) .. "/" .. folder .. "/" .. encoded_filename
end

local function region_ranks(ctx)
  local priority = ctx.settings.region_priority
  if priority == "auto" then priority = language_regions[ctx.language] end
  local ranks = {}
  for index, region in ipairs(regions[priority] or regions.us) do
    ranks[region] = index
  end
  return ranks
end

local function decode_filename(filename)
  if not filename:match(".+%.png$") or filename:find("[/:\\?#|%c]")
      or filename:gsub("%%%x%x", ""):find("%", 1, true) then
    return
  end
  local decoded = filename:gsub("%%(%x%x)", function(hex)
    return string.char(tonumber(hex, 16))
  end)
  if decoded:find("..", 1, true) or decoded:find("[/\\%c]") or not utf8.len(decoded) then return end
  return decoded
end

local function strip_ext_and_region(name)
  local title, subtitle = name:sub(1, -5):match("^%s*(.-)%s*$"), nil
  while true do
    local prefix, block = title:match("^(.-)%s*(%b())$")
    if not block then prefix, block = title:match("^(.-)%s*(%b[])$") end
    if not block then return title, subtitle end
    title, subtitle = prefix, block:sub(2, -2)
  end
end

local function normalize_match(value)
  return (value:lower():gsub("[^%w\128-\255]", ""))
end

local function match_score(title, query, words)
  local normalized = normalize_match(title)
  if normalized == query then return 3 end
  local lower = title:lower()
  local title_words = {}
  for word in lower:gmatch("[%w\128-\255]+") do title_words[word] = true end
  for _, word in ipairs(words) do
    if not title_words[word] then
      return normalized:find(query, 1, true) and 1 or nil
    end
  end
  return 2
end

local function parse_index_html(html)
  local links = html:gmatch('<a%s+href="([^"]+%.png)"')
  return function()
    for href in links do
      local filename = href:gsub("&amp;", "&")
      local name = decode_filename(filename)
      if name then return filename, name end
    end
  end
end

function M.search(ctx, query)
  local system = systems[ctx.platform]
  if not system then return {} end
  local normalized = normalize_match(query)
  if normalized == "" then return {} end
  local words = {}
  for word in query:lower():gmatch("[%w\128-\255]+") do words[#words + 1] = word end

  local url = build_url(system, "Named_Boxarts", "")
  local html = arcadock.cache.get(url)
  if not html then
    local response = arcadock.http.get(url)
    if response.status ~= 200 then error("Libretro Thumbnails HTTP " .. response.status) end
    html = response.body
    if #html <= 2 * 1024 * 1024 then arcadock.cache.set(url, html, 1800) end
  end
  local ranks, matches = region_ranks(ctx), {}
  for filename, name in parse_index_html(html) do
    local title, subtitle = strip_ext_and_region(name)
    local score = match_score(title, normalized, words)
    if score then
      local rank = math.huge
      for region in (subtitle or ""):gmatch("[^,]+") do
        local index = ranks[region:match("^%s*(.-)%s*$")]
        if index then rank = math.min(rank, index) end
      end
      matches[#matches + 1] = {
        filename = filename, title = title, subtitle = subtitle, score = score, rank = rank,
      }
    end
  end
  table.sort(matches, function(a, b)
    if a.score ~= b.score then return a.score > b.score end
    if a.rank ~= b.rank then return a.rank < b.rank end
    return a.filename < b.filename
  end)
  local results = {}
  for index = 1, math.min(10, #matches) do
    local entry = matches[index]
    results[index] = {
      id = ctx.platform .. "|" .. entry.filename, title = entry.title, subtitle = entry.subtitle,
      thumb_url = build_url(system, "Named_Boxarts", entry.filename), platforms = { ctx.platform },
    }
  end
  return results
end

function M.fetch(ctx, req)
  local platform, filename = req.id:match("^([^|]+)|(.+)$")
  local system = systems[platform]
  local name = system and decode_filename(filename)
  if not name then error("无效的 Libretro ID") end
  local title = strip_ext_and_region(name)
  local assets = {}
  if req.want_artwork then
    for _, slot in ipairs(req.slots) do
      if slot == "cover_p" then
        assets.cover_p = { build_url(system, "Named_Boxarts", filename) }
      elseif slot == "screenshots" then
        assets.screenshots = {
          build_url(system, "Named_Snaps", filename),
          build_url(system, "Named_Titles", filename),
        }
      end
    end
  end
  return { external_id = req.id, metadata = { title = title }, assets = next(assets) and assets or nil }
end

function M.test(ctx)
  local status = arcadock.http.get(build_url(systems.gba, "Named_Boxarts", ""), { allow_error = true }).status
  if status == 200 then return { ok = true, message = "Libretro Thumbnails 连接正常" } end
  return { ok = false, message = "Libretro Thumbnails HTTP " .. status }
end

return M
