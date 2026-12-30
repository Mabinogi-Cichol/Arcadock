local M = {}
local api = "https://api.bgm.tv/v0/"
local platform_tags = {
  ["3ds"] = "3DS", nds = "NDS", switch = "NS", wiiu = "WiiU", wii = "Wii",
  gc = "NGC", gba = "GBA", gbc = "GBC", gb = "GB", n64 = "N64",
  snes = "SFC", nes = "FC", psx = "PS", ps2 = "PS2", ps3 = "PS3",
  psp = "PSP", psvita = "PSV", pc = "PC", dreamcast = "DC", saturn = "SS",
  megadrive = "MD", arcade = "ARC", xbox = "Xbox", xbox360 = "Xbox360",
}
local tag_platforms = { Switch = "switch", GC = "gc", SNES = "snes", NES = "nes", PS1 = "psx", PSX = "psx" }
for platform, tag in pairs(platform_tags) do tag_platforms[tag] = platform end

local function nonempty(value)
  if type(value) == "string" and value:match("%S") then return value end
end

local function headers(token)
  local result = { ["User-Agent"] = "Arcadock/0.1 (https://github.com/arcadock)" }
  if token then result.Authorization = "Bearer " .. token end
  return result
end

local function decode(response)
  if response.status ~= 200 then error("Bangumi HTTP " .. response.status) end
  return arcadock.json.decode(response.body)
end

local function subject(ctx, id)
  return decode(arcadock.http.get(api .. "subjects/" .. id, {
    headers = headers(nonempty(ctx.settings.access_token)),
  }))
end

local function titles(ctx, row)
  local primary, alternate = nonempty(row.name), nonempty(row.name_cn)
  if ctx.language == "zh-Hans" or ctx.language == "zh-Hant" then
    primary, alternate = alternate, primary
  end
  if not primary then return alternate end
  if primary == alternate then return primary end
  return primary, alternate
end

local function candidate(ctx, row, confidence)
  local title, alias = titles(ctx, row)
  local images = row.images or {}
  local date = nonempty(row.date)
  local platforms, seen = {}, {}
  for _, tag in ipairs(row.meta_tags or {}) do
    local platform = tag_platforms[tag]
    if platform and not seen[platform] then
      platforms[#platforms + 1] = platform
      seen[platform] = true
    end
  end
  return {
    id = tostring(row.id), title = title, aliases = alias and { alias } or nil,
    thumb_url = nonempty(images.common) or nonempty(images.large),
    year = date and date:match("^%d%d%d%d"), confidence = confidence,
    platforms = #platforms > 0 and platforms or nil,
  }
end

function M.search(ctx, query)
  local saved = ctx.external_ids.bangumi
  local id = query:lower():match("^bgm[:=](%d+)$") or (saved and saved:match("^%d+$"))
  if id then return { candidate(ctx, subject(ctx, id), 1) } end

  local filter = { type = { 4 } }
  -- Omitting nsfw includes both general-audience and NSFW results.
  if not ctx.settings.include_nsfw then filter.nsfw = false end
  local request_headers = headers(nonempty(ctx.settings.access_token))
  request_headers["Content-Type"] = "application/json"
  local function search_rows()
    return decode(arcadock.http.post(api .. "search/subjects?limit=10", {
      headers = request_headers,
      body = arcadock.json.encode({ keyword = query, filter = filter }),
    })).data
  end
  local tag = platform_tags[ctx.platform]
  if tag then filter.meta_tags = { tag } end
  local rows = search_rows()
  if tag and #rows == 0 then
    filter.meta_tags = nil
    rows = search_rows()
  end
  local results = {}
  for _, row in ipairs(rows) do
    results[#results + 1] = candidate(ctx, row)
  end
  return results
end

local function tags(row)
  local result, seen = {}, {}
  local function add(name)
    if #result < 20 and nonempty(name) and not seen[name] then
      seen[name] = true
      result[#result + 1] = name
    end
  end
  for _, name in ipairs(row.meta_tags or {}) do add(name) end
  for _, tag in ipairs(row.tags or {}) do add(tag.name) end
  return #result > 0 and result or nil
end

local function companies(row)
  local developers, publishers = {}, {}
  local fields = {
    ["开发"] = developers, ["开发商"] = developers,
    ["发行"] = publishers, ["发行商"] = publishers,
  }
  for _, entry in ipairs(row.infobox or {}) do
    local names = fields[entry.key]
    if names then
      if nonempty(entry.value) then
        names[#names + 1] = entry.value
      elseif type(entry.value) == "table" then
        for _, item in ipairs(entry.value) do
          if nonempty(item.v) then names[#names + 1] = item.v end
        end
      end
    end
  end
  return #developers > 0 and developers or nil, #publishers > 0 and publishers or nil
end

local function artwork(req, images)
  if not req.want_artwork or not images then return nil end
  for _, slot in ipairs(req.slots) do
    if slot == "cover_p" then
      local large, common = nonempty(images.large), nonempty(images.common)
      local first = large or common
      if not first then return nil end
      local covers = { first }
      if common and common ~= first then covers[2] = common end
      return { cover_p = covers }
    end
  end
end

function M.fetch(ctx, req)
  if not req.id:match("^%d+$") then error("无效的 Bangumi ID") end
  local row = subject(ctx, req.id)
  local developers, publishers = companies(row)
  local summary = nonempty(row.summary)
  return {
    external_id = tostring(row.id),
    metadata = {
      title = titles(ctx, row),
      original_title = nonempty(row.name),
      summary = summary and (summary:match("^%s*(.-)%s*$")),
      release_date = nonempty(row.date),
      tags = tags(row), developers = developers, publishers = publishers,
    },
    assets = artwork(req, row.images),
  }
end

function M.test(ctx)
  local token = nonempty(ctx.settings.access_token)
  local endpoint = token and "me" or "subjects/716"
  local response = arcadock.http.get(api .. endpoint, { headers = headers(token) })
  if response.status == 200 then
    return { ok = true, message = token and "Bangumi 连接与 Access Token 校验正常" or "Bangumi 连接正常" }
  end
  if token and response.status == 401 then
    return { ok = false, message = "Bangumi Access Token 无效或已过期" }
  end
  return { ok = false, message = "Bangumi HTTP " .. response.status }
end

return M
