local M = {}
local locales = {
  ["zh-Hans"] = "zh-Hans", ["zh-Hant"] = "zh-Hant", en = "en-US",
  ja = "ja-JP", ko = "ko-KR", de = "de-DE", fr = "fr-FR", es = "es-ES",
  ru = "ru-RU", ["pt-BR"] = "pt-BR", it = "it-IT", pl = "pl-PL",
}

local function nonempty(value)
  if type(value) == "string" and value:match("%S") then return value end
end

local function fields(value)
  return type(value) == "table" and value or {}
end

local function locale(language)
  return locales[language] or nonempty(language) or "en-US"
end

local function image_url(value)
  if not nonempty(value) then return end
  if value:sub(1, 2) == "//" then return "https:" .. value end
  return value
end

local function catalog(ctx, query, limit, allow_error)
  return arcadock.http.get("https://catalog.gog.com/v1/catalog", {
    query = {
      query = query, productType = "in:game,pack", locale = locale(ctx.language),
      countryCode = ctx.settings.country_code, limit = limit,
    },
    allow_error = allow_error,
  })
end

local function decode(response)
  if response.status ~= 200 then error("GOG HTTP " .. response.status) end
  return arcadock.json.decode(response.body)
end

local function product(id, language, allow_missing)
  local response = arcadock.http.get("https://api.gog.com/products/" .. id, {
    query = { expand = "description,screenshots", locale = language },
  })
  if allow_missing and response.status == 404 then return end
  return decode(response)
end

local function names(values, unique)
  local result, seen = {}, {}
  for _, value in ipairs(fields(values)) do
    local name = nonempty(value) or nonempty(fields(value).name)
    if name and (not unique or not seen[name]) then
      result[#result + 1] = name
      seen[name] = true
    end
  end
  return result
end

local function thumbnail(row)
  return image_url(row.coverVertical) or image_url(row.coverHorizontal)
    or image_url(fields(row.images).icon)
end

local function slug_alias(row)
  local slug = nonempty(row.slug)
  if not slug then return end
  local alias = slug:gsub("[_-]+", " "):gsub("%s+", " "):match("^%s*(.-)%s*$")
  if not nonempty(alias) then return end
  local title = nonempty(row.title)
  if title and alias:lower() == title:lower() then return end
  return alias
end

function M.search(ctx, query)
  local saved = nonempty(ctx.external_ids.gog)
  local id = query:lower():match("^gog[:=](%d+)$") or (saved and saved:match("^%d+$"))
  if id then
    local row = product(id, locale(ctx.language), true)
    if not row or not nonempty(row.title) then return {} end
    return {{ id = id, title = row.title, thumb_url = thumbnail(row), confidence = 1 }}
  end

  local results = {}
  for _, row in ipairs(fields(decode(catalog(ctx, query, 10)).products)) do
    local date = nonempty(row.releaseDate)
    local alias = slug_alias(row)
    results[#results + 1] = {
      id = tostring(row.id), title = row.title, thumb_url = thumbnail(row),
      aliases = alias and { alias } or nil,
      developers = names(row.developers), publishers = names(row.publishers),
      year = date and date:match("^%d%d%d%d"),
    }
  end
  return results
end

local function summary(row)
  local description = fields(row.description)
  for _, key in ipairs({ "lead", "full" }) do
    local html = nonempty(description[key])
    if html then
      local text = arcadock.html.strip_tags(html):match("^%s*(.-)%s*$")
      if nonempty(text) then return text end
    end
  end
end

local function catalog_product(ctx, id, query)
  if not query then return {} end
  local response = catalog(ctx, query, 10, true)
  if response.status == 200 then
    local body = fields(arcadock.json.decode(response.body, true))
    for _, row in ipairs(fields(body.products)) do
      if type(row) == "table" and tostring(row.id) == id then return row end
    end
  end
  return {}
end

local function screenshots(row)
  local result, seen = {}, {}
  for _, screenshot in ipairs(fields(row.screenshots)) do
    for _, image in ipairs(fields(fields(screenshot).formatted_images)) do
      local url = image_url(fields(image).image_url)
      if url then
        if not seen[url] then
          result[#result + 1] = url
          seen[url] = true
          if #result == 16 then return result end
        end
        break
      end
    end
  end
  return result
end

function M.fetch(ctx, req)
  if not req.id:match("^%d+$") then error("无效的 GOG ID") end
  local language = locale(ctx.language)
  local row = product(req.id, language)
  local title, description = nonempty(row.title), summary(row)
  if ctx.fallback_language and (not title or not description) then
    local fallback = locale(ctx.fallback_language)
    if fallback ~= language then
      local translated = product(req.id, fallback)
      title = title or nonempty(translated.title)
      description = description or summary(translated)
    end
  end

  local slots = {}
  if req.want_artwork then
    for _, slot in ipairs(req.slots) do slots[slot] = true end
  end
  local date = nonempty(row.releaseDate) or nonempty(row.release_date)
  local developers, publishers = names(row.developers), names(row.publishers)
  local tags = names(row.genres, true)
  local cover_p, cover_wide = image_url(row.coverVertical), image_url(row.coverHorizontal)
  if not date or #developers == 0 or #publishers == 0 or #tags == 0
      or (slots.cover_p and not cover_p) or (slots.cover_wide and not cover_wide) then
    local entry = catalog_product(ctx, req.id, nonempty(row.slug) or title)
    date = date or nonempty(entry.releaseDate)
    if #developers == 0 then developers = names(entry.developers) end
    if #publishers == 0 then publishers = names(entry.publishers) end
    if #tags == 0 then tags = names(entry.genres, true) end
    cover_p = cover_p or image_url(entry.coverVertical)
    cover_wide = cover_wide or image_url(entry.coverHorizontal)
  end
  local images, assets = fields(row.images), {}
  local urls = {
    cover_p = cover_p, cover_wide = cover_wide, hero = image_url(images.background),
    logo = image_url(images.logo2x) or image_url(images.logo),
    icon = image_url(images.icon) or image_url(images.sidebarIcon2x) or image_url(images.sidebarIcon),
  }
  for slot, url in pairs(urls) do
    if slots[slot] then assets[slot] = { url } end
  end
  if slots.screenshots then
    local gallery = screenshots(row)
    if #gallery > 0 then assets.screenshots = gallery end
  end
  return {
    external_id = req.id,
    metadata = {
      title = title, summary = description, developers = developers, publishers = publishers,
      release_date = date and (date:gsub("^(%d%d%d%d)%.(%d%d)%.(%d%d)$", "%1-%2-%3")),
      tags = tags,
    },
    assets = next(assets) and assets or nil,
  }
end

function M.test(ctx)
  local status = catalog(ctx, "Witcher", 1, true).status
  if status == 200 then return { ok = true, message = "GOG Catalog 连接正常" } end
  return { ok = false, message = "GOG Catalog HTTP " .. status }
end

return M
