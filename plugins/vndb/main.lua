local M = {}
local api = "https://api.vndb.org/kana/"
local search_fields = "id,title,alttitle,released,titles{lang,title,official,main},image{url,sexual,violence},developers{name,original}"
local detail_fields = search_fields
  .. ",description,tags{name,rating,spoiler},screenshots{url,sexual,violence,thumbnail,dims}"

local function normalized_id(input)
  local digits = input and input:match("^v?(%d+)$")
  return digits and ("v" .. digits)
end

local function query(filter, fields, limit, batch)
  local response = arcadock.http.post(api .. "vn", {
    headers = { ["Content-Type"] = "application/json" },
    body = arcadock.json.encode({
      filters = filter, fields = fields, results = limit,
      sort = filter[1] == "search" and "searchrank" or "id",
    }),
  })
  if batch and response.status == 400 and response.body:lower():find("too much data selected", 1, true) then
    error("VNDB batch response exceeds its size limit")
  end
  if response.status ~= 200 then error("VNDB HTTP " .. response.status) end
  return arcadock.json.decode(response.body).results
end

local function nonempty(value)
  if type(value) == "string" and value:match("%S") then return value end
end

local function add_name(names, seen, value)
  if nonempty(value) and not seen[value] then
    seen[value] = true
    names[#names + 1] = value
  end
end

local function localized_title(row, ctx)
  local languages, seen = {}, {}
  add_name(languages, seen, ctx.settings.title_lang)
  for _, lang in ipairs(ctx.languages or {}) do add_name(languages, seen, lang) end
  for _, lang in ipairs({ "zh-Hans", "zh-Hant", "ja", "en", "ko" }) do
    add_name(languages, seen, lang)
  end
  for _, lang in ipairs(languages) do
    local best, score
    for _, title in ipairs(row.titles or {}) do
      if type(title.lang) == "string" and title.lang:lower() == lang:lower() and nonempty(title.title) then
        local rank = (title.main and 2 or 0) + (title.official and 1 or 0)
        if not best or rank > score then best, score = title.title, rank end
      end
    end
    if best then return best end
  end
  return nonempty(row.alttitle) or row.title
end

local function allowed_image(ctx, image)
  return type(image) == "table" and nonempty(image.url)
    and type(image.sexual) == "number" and image.sexual <= tonumber(ctx.settings.max_sexual_level)
    and type(image.violence) == "number" and image.violence <= tonumber(ctx.settings.max_violence_level)
end

local function developer_names(row)
  local names, seen = {}, {}
  for _, developer in ipairs(row.developers or {}) do
    add_name(names, seen, developer.name)
    add_name(names, seen, developer.original)
  end
  return #names > 0 and names or nil
end

function M.search(ctx, term)
  local id = term:lower():match("^v%d+$") or normalized_id(ctx.external_ids.vndb)
  local filter = id and { "id", "=", id } or { "search", "=", term }
  local results = {}
  for _, row in ipairs(query(filter, search_fields, id and 1 or 10)) do
    local title = localized_title(row, ctx)
    local released = nonempty(row.released)
    local year = released and released:match("^%d%d%d%d")
    local original = nonempty(row.alttitle) or row.title
    local developers = developer_names(row)
    local subtitle = {}
    if year then subtitle[#subtitle + 1] = year end
    if developers then subtitle[#subtitle + 1] = developers[1] end
    if original ~= title then subtitle[#subtitle + 1] = original end
    local aliases, seen = {}, {}
    add_name(aliases, seen, row.title)
    add_name(aliases, seen, row.alttitle)
    for _, entry in ipairs(row.titles or {}) do add_name(aliases, seen, entry.title) end
    results[#results + 1] = {
      id = row.id, title = title, aliases = #aliases > 0 and aliases or nil, year = year,
      developers = developers,
      subtitle = #subtitle > 0 and table.concat(subtitle, " · ") or nil,
      thumb_url = allowed_image(ctx, row.image) and row.image.url or nil,
      confidence = id and 1 or nil,
    }
  end
  return results
end

local bbcode = { url = true, b = true, i = true, u = true, s = true, spoiler = true,
  code = true, quote = true, raw = true, sub = true, sup = true }

local function clean_summary(summary)
  if not nonempty(summary) then return nil end
  return (summary:gsub("%[/?([%a]+)[^%]]*%]", function(tag)
    if bbcode[tag:lower()] then return "" end
  end))
end

local function filtered_tags(ctx, row)
  local ranked = {}
  local limit = tonumber(ctx.settings.tag_spoiler_level)
  for _, tag in ipairs(row.tags or {}) do
    if tag.spoiler <= limit then ranked[#ranked + 1] = tag end
  end
  table.sort(ranked, function(a, b)
    if a.rating == b.rating then return a.name < b.name end
    return a.rating > b.rating
  end)
  local tags = {}
  for i = 1, math.min(#ranked, 12) do tags[i] = ranked[i].name end
  return #tags > 0 and tags or nil
end

local function artwork(ctx, req, row)
  local assets, slots = {}, {}
  for _, slot in ipairs(req.slots) do slots[slot] = true end
  if slots.cover_p and allowed_image(ctx, row.image) then assets.cover_p = { row.image.url } end
  if slots.hero or slots.cover_wide then
    local ranked = {}
    for _, image in ipairs(row.screenshots or {}) do
      if allowed_image(ctx, image) then
        local width, height = table.unpack(image.dims or {})
        if not width or width > height then
          ranked[#ranked + 1] = { url = image.url, pixels = width and width * height or 0 }
        end
      end
    end
    table.sort(ranked, function(a, b)
      if a.pixels == b.pixels then return a.url < b.url end
      return a.pixels > b.pixels
    end)
    local urls = {}
    for i, image in ipairs(ranked) do urls[i] = image.url end
    if #urls > 0 then
      if slots.hero then assets.hero = urls end
      if slots.cover_wide then
        assets.cover_wide = {}
        for i, url in ipairs(urls) do assets.cover_wide[i] = url end
      end
    end
  end
  if next(assets) then return assets end
end

function M.fetch(ctx, req)
  local id = normalized_id(req.id)
  if not id then error("无效的 VNDB ID") end
  local row
  if req.batch_row then
    row = req.batch_row.row
  else
    row = query({ "id", "=", id }, detail_fields, 1)[1]
  end
  if not row then error("VNDB 未找到该 ID") end
  return {
    external_id = row.id,
    metadata = {
      title = localized_title(row, ctx),
      summary = clean_summary(row.description),
      tags = filtered_tags(ctx, row),
      developers = developer_names(row),
      release_date = nonempty(row.released),
      original_title = nonempty(row.alttitle) or nonempty(row.title),
    },
    assets = req.want_artwork and artwork(ctx, req, row) or nil,
  }
end

function M.fetch_batch(_, ids)
  local filters, requested = { "or" }, {}
  for _, original in ipairs(ids) do
    local id = normalized_id(original)
    if id then
      if not requested[id] then filters[#filters + 1] = { "id", "=", id } end
      requested[id] = true
    end
  end
  local rows, results = {}, {}
  local count = #filters - 1
  if count > 0 then
    for _, row in ipairs(query(count == 1 and filters[2] or filters, detail_fields, count, true)) do
      if type(row) == "table" and requested[row.id] then rows[row.id] = row end
    end
  end
  for _, original in ipairs(ids) do
    local id = normalized_id(original)
    if id then results[original] = { row = rows[id] } end
  end
  return results
end

function M.test()
  local response = arcadock.http.get(api .. "stats")
  local ok = response.status == 200
  return { ok = ok, message = ok and "VNDB API 连接正常" or ("VNDB HTTP " .. response.status) }
end

return M
