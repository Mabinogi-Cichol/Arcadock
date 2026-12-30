local M = {}
local endpoints = {
  cn = "https://raw.githubusercontent.com/blawar/titledb/master/CN.zh.json",
  hk = "https://www.nintendo.com/hk/data/json/switch_software.json",
  jp = "https://search.nintendo.jp/nintendo_soft/search.json",
}
local orders = {
  cn = { "cn", "hk", "jp" },
  hk = { "hk", "cn", "jp" },
  jp = { "jp", "hk", "cn" },
}
local image_cdn = "https://img-eshop.cdn.nintendo.net/i/"

local function nonempty(value)
  if type(value) == "string" and value:match("%S") then return value end
end

local function fields(value)
  return type(value) == "table" and value or {}
end

local function nsuid(value)
  local id = tostring(value)
  if #id == 14 and id:match("^%d+$") then return id end
end

local function parse_id(value, allow_bare)
  if not nonempty(value) then return end
  value = value:lower()
  local region, id = value:match("^(%a+):(%d+)$")
  if orders[region] then return nsuid(id), region end
  local explicit = value:match("^nsuid[:=](%d+)$")
  if explicit then return nsuid(explicit) end
  if #value == 16 and value:match("^%x+$") then return value end
  if allow_bare then return nsuid(value) end
end

local function preferred_region(ctx)
  local region = ctx.settings.region
  if orders[region] then return region end
  if ctx.language == "zh-Hans" then return "cn" end
  if ctx.language == "zh-Hant" then return "hk" end
  return "jp"
end

local function simplified(ctx)
  if ctx.language == "zh-Hans" then return true end
  if ctx.language == "zh-Hant" then return false end
  return preferred_region(ctx) == "cn"
end

local function request(region, query, limit)
  return arcadock.http.get(endpoints[region], {
    query = region == "jp" and { q = query, limit = limit, opt_hard = "1_HAC" } or nil,
    allow_error = true,
    timeout_secs = 8,
  })
end

local function rows(region, query)
  local url = endpoints[region]
  local raw = region ~= "jp" and arcadock.cache.get(url)
  if not raw then
    local response = request(region, query, 10)
    if response.status ~= 200 then return {} end
    raw = response.body
    if region ~= "jp" and #raw <= 2 * 1024 * 1024 then arcadock.cache.set(url, raw, 1800) end
  end
  local body = fields(arcadock.json.decode(raw, true))
  if region == "jp" then return fields(fields(body.result).items) end
  return body
end

local function row_id(region, row, key)
  if region == "cn" then return nsuid(row.nsuId) or nsuid(key) end
  if region == "hk" then
    local link = nonempty(row.link) or ""
    return nsuid(link:match("/(%d+)$") or link:match("/(%d+)[/?#]"))
  end
  return nsuid(row.id)
end

local function choose_localized(use_sc, traditional, simplified_value)
  if use_sc then return nonempty(simplified_value) or nonempty(traditional) end
  return nonempty(traditional) or nonempty(simplified_value)
end

local function title(region, row, use_sc)
  if region == "cn" then return nonempty(row.name) end
  if region == "hk" then return choose_localized(use_sc, row.title, row.title_sc) end
  return nonempty(row.title)
end

local function hk_image(row, use_sc)
  local image = choose_localized(use_sc, row.thumb_img, row.thumb_img_sc)
  if not image then return end
  if image:match("^https?://") then return image end
  if image:sub(1, 2) == "//" then return "https:" .. image end
  if image:sub(1, 1) == "/" then return "https://www.nintendo.com" .. image end
  return "https://www.nintendo.com/hk/switch/img/" .. image
end

local function artwork(region, row, use_sc)
  if region == "cn" then
    local banner, icon = nonempty(row.bannerUrl), nonempty(row.iconUrl)
    return { cover_p = icon, cover_wide = banner, hero = banner, icon = icon }
  end
  if region == "hk" then return { cover_p = hk_image(row, use_sc) } end
  local hash = nonempty(row.iurl)
  return { cover_p = hash and (image_cdn .. hash .. ".jpg") }
end

local function date(region, row)
  local year, month, day
  if region == "cn" then
    year, month, day = tostring(row.releaseDate):match("^(%d%d%d%d)(%d%d)(%d%d)$")
  elseif region == "hk" then
    year, month, day = tostring(row.release_date):match("^(%d%d%d%d)%.(%d%d?)%.(%d%d?)$")
  else
    year, month, day = tostring(row.pdate):match("^(%d%d%d%d)%-(%d%d)%-(%d%d)")
  end
  if year then return string.format("%s-%02d-%02d", year, tonumber(month), tonumber(day)) end
end

local function find(id, region, ctx)
  for _, source in ipairs(region and { region } or orders[preferred_region(ctx)]) do
    -- Only TitleDB exposes TitleID. Other sources can verify an NSUID.
    if source == "cn" or nsuid(id) then
      for key, value in pairs(rows(source, id)) do
        local row = fields(value)
        local candidate = row_id(source, row, key)
        if candidate and (candidate == id or (source == "cn" and tostring(row.id):lower() == id)) then
          return source, candidate, row
        end
      end
    end
  end
end

local function candidate(region, id, row, name, use_sc)
  local released = date(region, row)
  local images = artwork(region, row, use_sc)
  return {
    id = region .. ":" .. id, title = name,
    thumb_url = images.cover_p or images.cover_wide,
    year = released and released:sub(1, 4),
  }
end

local function matches(name, query)
  return name and name:lower():find(query, 1, true)
end

function M.search(ctx, query)
  local use_sc = simplified(ctx)
  local id, region = parse_id(query)
  local explicit_nsuid = id ~= nil and nsuid(id) ~= nil and region == nil
  if not id then id, region = parse_id(ctx.external_ids.nintendo_switch, true) end
  if id then
    local source, found, row = find(id, region, ctx)
    local name = row and title(source, row, use_sc)
    if not name then return {} end
    local result = candidate(source, found, row, name, use_sc)
    if explicit_nsuid then result.id = found end
    result.confidence = 1
    return { result }
  end

  local keyword = query:match("^%s*(.-)%s*$"):lower()
  local results, seen = {}, {}
  if keyword == "" then return results end
  for _, source in ipairs(orders[preferred_region(ctx)]) do
    local entries = rows(source, query)
    -- TitleDB is keyed by NSUID. Order its matches before applying the shared limit.
    local local_results = {}
    local function collect(key, value)
      local row = fields(value)
      local name = title(source, row, use_sc)
      if name and (source == "jp" or matches(name, keyword)
          or (source == "hk" and (matches(nonempty(row.title), keyword)
            or matches(nonempty(row.title_sc), keyword)))) then
        local found = row_id(source, row, key)
        if found then local_results[#local_results + 1] = candidate(source, found, row, name, use_sc) end
      end
    end
    if source == "cn" then
      for key, value in pairs(entries) do collect(key, value) end
      table.sort(local_results, function(a, b) return a.id < b.id end)
    else
      for key, value in ipairs(entries) do collect(key, value) end
    end
    for _, result in ipairs(local_results) do
      local key = result.id:sub(4)
      if not seen[key] then
        seen[key] = true
        results[#results + 1] = result
        if #results == 10 then return results end
      end
    end
  end
  return results
end

local function strings(value)
  if type(value) == "string" then return nonempty(value) and { value } or nil end
  local result = {}
  for _, item in ipairs(fields(value)) do
    if nonempty(item) then result[#result + 1] = item end
  end
  return #result > 0 and result or nil
end

function M.fetch(ctx, req)
  local id, region = parse_id(req.id, true)
  if not id then error("无效的 Switch ID") end
  local source, found, row = find(id, region, ctx)
  if not row then error("找不到 Switch 游戏：" .. req.id) end

  local use_sc = simplified(ctx)
  local maker = source == "hk" and row.maker_publisher or row.maker
  local tags = row.category
  if source == "hk" and use_sc and nonempty(row.category_sc) then tags = row.category_sc end
  if source == "hk" and not nonempty(tags) then tags = row.category_sc end
  if source == "jp" then tags = row.genre end
  local assets = {}
  if req.want_artwork then
    local images = artwork(source, row, use_sc)
    for _, slot in ipairs(req.slots) do
      if images[slot] then assets[slot] = { images[slot] } end
      if slot == "screenshots" and source == "cn" then
        local gallery = {}
        for _, image in ipairs(fields(row.screenshots)) do
          if nonempty(image) then gallery[#gallery + 1] = image end
          if #gallery == 16 then break end
        end
        if #gallery > 0 then assets.screenshots = gallery end
      end
    end
  end
  return {
    external_id = source .. ":" .. found,
    metadata = {
      title = title(source, row, use_sc),
      summary = nonempty(source == "cn" and row.description or (source == "jp" and row.text)),
      developers = strings(source == "cn" and row.developer or maker),
      publishers = strings(source == "cn" and row.publisher or maker),
      release_date = date(source, row), tags = strings(tags),
    },
    assets = next(assets) and assets or nil,
  }
end

function M.test(ctx)
  local status = request("jp", "zelda", 1).status
  if status == 200 then return { ok = true, message = "Switch 官方搜索接口连接正常" } end
  return { ok = false, message = "Switch 官方搜索 HTTP " .. status }
end

return M
