local M = {}
local site = "https://www.dlsite.com"
local headers = { Cookie = "adultchecked=1", ["User-Agent"] = "Arcadock/1 (DLsite metadata)" }
local sections = {
  all = { "maniax", "home", "pro", "soft" },
  all_ages = { "home", "soft" },
  r18 = { "maniax", "pro" },
}
local locales = {
  ["zh-cn"] = "zh_CN", ["zh-hans"] = "zh_CN",
  ["zh-tw"] = "zh_TW", ["zh-hant"] = "zh_TW",
  en = "en_US", ["en-us"] = "en_US",
  ja = "ja_JP", ["ja-jp"] = "ja_JP",
}

local function normalized_id(value)
  if type(value) ~= "string" then return nil end
  local prefix, digits = value:upper():match("^([RV]J)([0-9]+)$")
  if digits and (#digits == 6 or #digits == 8) then return prefix .. digits end
end

local function percent_encode(s)
  return (s:gsub("[^A-Za-z0-9._~-]", function(byte)
    return string.format("%%%02X", byte:byte())
  end))
end

local function trim(value)
  if type(value) ~= "string" then return nil end
  return value:match("^%s*(%S.-)%s*$")
end

local function image_url(value)
  if type(value) ~= "string" then return nil end
  if value:sub(1, 2) == "//" then value = "https:" .. value end
  if value:match("^https://img%.dlsite%.jp/") then return value end
end

local function main_image(row)
  return type(row.image_main) == "table" and image_url(row.image_main.url) or nil
end

local function get_json(path)
  local response = arcadock.http.get(site .. path, { headers = headers })
  if response.status ~= 200 then error("DLsite HTTP " .. response.status) end
  return arcadock.json.decode(response.body)
end

local function product(id, locale)
  local rows = get_json("/maniax/api/=/product.json?workno=" .. id .. "&locale=" .. locale)
  local row = rows[1]
  if type(row) == "table" and normalized_id(row.workno) == id
    and row.site_id ~= "books" and row.work_category ~= "books" then
    return row
  end
end

local function localized_product(ctx, id)
  local requested, seen = {}, {}
  for _, language in ipairs(ctx.languages) do
    local locale = locales[language:lower():gsub("_", "-")]
    if locale and not seen[locale] then
      seen[locale] = true
      requested[#requested + 1] = locale
    end
  end
  if not seen.ja_JP then requested[#requested + 1] = "ja_JP" end
  local tried_japanese = false
  for _, locale in ipairs(requested) do
    tried_japanese = tried_japanese or locale == "ja_JP"
    local row = product(id, locale)
    if not row then return nil end
    if trim(row.work_name) then return row, locale, tried_japanese end
  end
end

local function attribute(markup, name)
  local _, value = markup:match("%s" .. name .. "%s*=%s*(['\"])(.-)%1")
  return value
end

function M.search(ctx, query)
  local id = normalized_id(query)
  if id then
    local row = localized_product(ctx, id)
    if not row then return {} end
    local maker = trim(row.maker_name)
    return {{
      id = id, title = trim(row.work_name), confidence = 1,
      developers = maker and { maker } or nil, thumb_url = main_image(row),
    }}
  end
  if query:upper():match("^BJ[0-9]+$") then return {} end

  local results, seen = {}, {}
  local keyword = percent_encode(query)
  for _, section in ipairs(sections[ctx.settings.sections or "all"]) do
    local category = (section == "home" or section == "maniax") and "/work_type_category/game" or ""
    local response = get_json("/" .. section .. "/fsr/ajax/=/language/jp" .. category .. "/keyword/" .. keyword)
    for attributes, card in response.search_result:gmatch("<li(%s[^>]-data%-list_item_product_id[^>]*)>(.-)</li%s*>") do
      local card_id = normalized_id(attribute(attributes, "data%-list_item_product_id"))
      if card_id and not seen[card_id] then
        local link = attribute(card, "link")
        local alt = attribute(card, "alt")
        if alt and not (link and link:match("^https://www%.dlsite%.com/books/")) then
          local title, maker = alt:match("^(.-)%s+%[([^%[%]]+)%]%s*$")
          title = trim(arcadock.html.strip_tags(title or alt))
          if title then
            maker = maker and trim(arcadock.html.strip_tags(maker))
            local thumbnails = attribute(card, ":thumb%-candidates")
            results[#results + 1] = {
              id = card_id, title = title, developers = maker and { maker } or nil,
              thumb_url = thumbnails and image_url(thumbnails:match("['\"]([^'\"]+)['\"]")) or nil,
            }
            seen[card_id] = true
          end
        end
      end
    end
  end
  return results
end

local function summary(row)
  for _, key in ipairs({ "intro_s", "intro", "introductions" }) do
    local value = trim(row[key])
    if value then
      local plain = trim(arcadock.html.strip_tags(value))
      if plain then return plain end
    end
  end
end

local function artwork(row, requested)
  local assets, slots = {}, {}
  for _, slot in ipairs(requested) do slots[slot] = true end
  local cover = main_image(row)
  if cover and slots.cover_wide then assets.cover_wide = { cover } end
  if cover and slots.cover_p then assets.cover_p = { cover } end
  if slots.screenshots and type(row.image_samples) == "table" then
    local screenshots = {}
    for _, image in ipairs(row.image_samples) do
      local url = type(image) == "table" and image_url(image.url)
      if url then screenshots[#screenshots + 1] = url end
    end
    if #screenshots > 0 then assets.screenshots = screenshots end
  end
  if next(assets) then return assets end
end

function M.fetch(ctx, req)
  local id = normalized_id(req.id)
  if not id then error("无效的 DLsite ID") end
  local row, locale, tried_japanese = localized_product(ctx, id)
  if not row then error("DLsite 未找到该 ID") end
  local japanese = locale == "ja_JP" and row or not tried_japanese and product(id, "ja_JP")
  local maker, date = trim(row.maker_name), trim(row.regist_date)
  local tags, seen = {}, {}
  if type(row.genres) == "table" then
    for _, genre in ipairs(row.genres) do
      local name = type(genre) == "table" and trim(genre.name)
      if name and not seen[name] then
        seen[name] = true
        tags[#tags + 1] = name
      end
    end
  end
  return {
    external_id = id,
    metadata = {
      title = trim(row.work_name), original_title = japanese and trim(japanese.work_name) or nil,
      developers = maker and { maker } or nil,
      release_date = date and date:match("^%d%d%d%d%-%d%d%-%d%d"),
      summary = summary(row), tags = tags,
    },
    assets = req.want_artwork and artwork(row, req.slots) or nil,
  }
end

function M.test()
  local path = "/home/fsr/ajax/=/language/jp/work_type_category/game/keyword/RPG"
  local response = arcadock.http.get(site .. path, { headers = headers, allow_error = true })
  local data = response.status == 200 and arcadock.json.decode(response.body, true)
  local ok = type(data) == "table" and type(data.search_result) == "string"
  return { ok = ok, message = ok and "DLsite API 连接正常" or "DLsite 搜索接口不可用" }
end

return M
