local M = {}
local base = "https://www.getchu.com/"
local search_url = base .. "php/search.phtml?genre="
local html_headers = {
  Cookie = "getchu_adalt_flag=getchu.com",
  ["User-Agent"] = "Mozilla/5.0",
  Referer = base,
}
local gate_error = "Getchu 年龄确认未通过"

local function request(url)
  return arcadock.http.get(url, { headers = html_headers })
end

local function decode(response)
  return (arcadock.encoding.decode(response.body, "euc-jp"):gsub(
    "(</?)([%a][%w]*)", function(prefix, tag) return prefix .. tag:lower() end))
end

local function is_age_gate(html)
  return html:find("getchu_adalt_flag", 1, true) or html:find("年齢確認", 1, true)
end

local function page(url)
  local response = request(url)
  if response.status ~= 200 then error("Getchu 请求失败（HTTP " .. response.status .. "）") end
  return decode(response)
end

local function trim(text)
  return (text:gsub("　", " "):match("^%s*(.-)%s*$"))
end

local function clean(html)
  if not html then return nil end
  local text = trim(arcadock.html.strip_tags(html)):gsub("%s+", " ")
  return text ~= "" and text or nil
end

local function attr(attributes, name)
  for key, _, value in attributes:gmatch("([%w_%-]+)%s*=%s*(['\"])(.-)%2") do
    if key:lower() == name then return value end
  end
  local start, stop = attributes:lower():find("%s" .. name .. "%s*=%s*[^%s'\"][^%s>]*")
  if start then return attributes:sub(start, stop):match("=%s*(%S+)") end
end

local function has_class(attributes, name)
  local classes = attr(attributes, "class") or ""
  return (" " .. classes:gsub("%s+", " ") .. " "):find(" " .. name .. " ", 1, true)
end

local editions = {
  "通常版", "初回限定版", "豪華限定版", "完全生産限定版", "初回版", "限定版",
  "廉価版", "ダウンロード版", "抱きまくらカバーセット", "抱き枕カバーセット",
}

local function title_for(ctx, original)
  if not ctx.settings.strip_edition_suffix then return original end
  local title = original
  while true do
    local previous = title
    for _, edition in ipairs(editions) do
      title = title:gsub("%(" .. edition .. "%)$", ""):gsub("（" .. edition .. "）$", "")
        :gsub("%[" .. edition .. "%]$", ""):gsub("【" .. edition .. "】$", "")
        :gsub(edition .. "$", "")
      if title ~= previous then
        title = trim(title)
        if title == "" then return previous end
        break
      end
    end
    if title == previous then return title end
  end
end

local function detail_url(id)
  return base .. "item/" .. id .. "/"
end

local function balanced_block(html, tag, start)
  local depth = 1
  local pattern = "()<(/?)" .. tag .. "%f[%s>][^>]*>"
  for offset, slash in html:sub(start):gmatch(pattern) do
    depth = depth + (slash == "/" and -1 or 1)
    if depth == 0 then return html:sub(start, start + offset - 2) end
  end
end

local function clean_brand(html)
  local brand = clean(html)
  if not brand then return nil end
  brand = trim(brand:gsub("（%s*このブランドの作品一覧%s*）$", ""))
  return brand ~= "" and brand or nil
end

local function absolute_url(url)
  if not url or url == "" then return nil end
  if url:match("^https?://") then return url end
  if url:sub(1, 2) == "//" then return "https:" .. url end
  return base .. (url:gsub("^%.%./", ""):gsub("^/", ""))
end

local function candidate(ctx, id, original, brand, date, thumb)
  local title = title_for(ctx, original)
  local year = date and date:match("^%d%d%d%d")
  return {
    id = id, title = title, aliases = title == original and { original } or { original, title },
    developers = brand and { brand } or nil, year = year,
    subtitle = year and brand and (year .. " · " .. brand) or year or brand,
    thumb_url = thumb, thumb_headers = thumb and { Referer = base } or nil,
  }
end

local function detail(id)
  local html = page(detail_url(id))
  local original, specs
  for attributes, body in html:gmatch("<h[12](%s[^>]*)>(.-)</h[12]%s*>") do
    if attr(attributes, "id") == "soft-title" then
      original = clean(body)
      if original then
        original = trim(original:gsub("（%s*このタイトルの関連商品%s*）$", ""))
        if original == "" then original = nil end
      end
      break
    end
  end
  for attributes, start in html:gmatch("<table(%s[^>]*)>()") do
    if attr(attributes, "id") == "soft_table" then
      specs = balanced_block(html, "table", start)
      break
    end
  end
  if not original or not specs then
    if is_age_gate(html) then error(gate_error) end
    error("Getchu 详情页缺少标题或规格表")
  end

  local fields = {}
  local pos = 1
  while true do
    local tr_start, tr_end = specs:find("<tr%f[%s>][^>]*>", pos)
    if not tr_start then break end
    local body = balanced_block(specs, "tr", tr_end + 1)
    if body and not body:find("<tr%f[%s>]") and not body:find("<table%f[%s>]") then
      local cells = body:gmatch("<t[dh]%f[%s>][^>]*>(.-)</t[dh]%s*>")
      local label = clean(cells())
      local value = cells()
      if label and value then
        fields[trim(label:gsub("：$", ""):gsub(":$", ""))] = value
      end
    end
    pos = tr_end + 1
  end
  return html, original, fields
end

local function image_paths(html, id)
  local prefix = "/brandnew/" .. id .. "/"
  local covers, samples, seen = {}, {}, {}
  for path in html:gmatch("(" .. prefix .. "%w+%.jpg)[%s'\"<>?]") do
    local filename = path:sub(#prefix + 1)
    if filename == "c" .. id .. "package.jpg" then
      covers[1] = absolute_url(path)
    elseif filename == "rc" .. id .. "package.jpg" then
      covers[2] = absolute_url(path)
    elseif filename:match("^c" .. id .. "sample%d+%.jpg$") and not seen[path] then
      seen[path] = true
      samples[#samples + 1] = absolute_url(path)
    end
  end
  return covers, samples
end

local function search_list(html)
  for attributes, start in html:gmatch("<ul(%s[^>]*)>()") do
    if has_class(attributes, "display") then return html:match("(.-)</ul%s*>", start) end
  end
end

local function search_candidate(ctx, item)
  local id, original
  for attributes, body in item:gmatch("<a(%s[^>]*)>(.-)</a%s*>") do
    local href = attr(attributes, "href") or ""
    if has_class(attributes, "blueb") then
      id, original = href:match("soft%.phtml%?id=(%d+)"), clean(body)
      if id and original then break end
    end
  end
  if not id or not original then return nil end

  local thumb, fallback
  for attributes in item:gmatch("<img(%s[^>]*)>") do
    thumb = attr(attributes, "data-original")
    if thumb and thumb ~= "" then break end
    fallback = fallback or attr(attributes, "src")
  end
  local brand_html = item:match("ブランド名%s*：%s*(.-)[\r\n]") or item:match("ブランド名%s*：%s*(.*)")
  local brand = brand_html and clean(brand_html:match("<a%f[%s>][^>]*>(.-)</a%s*>")
    or brand_html:match("^[^<]*"))
  local date = clean(item)
  date = date and date:match("発売日%s*：%s*(%d%d%d%d)")
  return candidate(ctx, id, original, brand, date, absolute_url(thumb) or absolute_url(fallback))
end

function M.search(ctx, term)
  local query = trim(term):lower()
  local bound = ctx.external_ids.getchu
  local id = query:match("^%d+$") or query:match("^getchu[:=%-](%d+)$")
    or query:match("^gc[:=%-](%d+)$") or (bound and bound:match("^%d+$"))
  if id then
    local html, original, fields = detail(id)
    local covers = image_paths(html, id)
    local result = candidate(ctx, id, original, clean_brand(fields["ブランド"]), clean(fields["発売日"]),
      covers[1] or covers[2])
    result.confidence = 1
    return { result }
  end

  local encoded = arcadock.encoding.percent_encode(arcadock.encoding.encode(term, "euc-jp"))
  local html = page(search_url .. ctx.settings.genre .. "&search_keyword=" .. encoded .. "&gc=gc&list_count=30")
  local list = search_list(html)
  if not list and is_age_gate(html) then error(gate_error) end
  local results = {}
  if list then
    local boundary = "<li%f[%s>][^>]*>"
    if not list:find(boundary) then boundary = "<!%-%-作品ループ部分%-%->" end
    list = list:gsub(boundary, "\0")
    for item in list:gmatch("%z([^%z]*)") do
      local result = search_candidate(ctx, item)
      if result then results[#results + 1] = result end
      if #results == 10 then break end
    end
  end
  return results
end

local summary_headings = { ["作品紹介"] = true, ["あらすじ"] = true, ["ストーリー"] = true, ["商品紹介"] = true }

local function summary_from(html)
  local sections = {}
  for attributes, heading, after in html:gmatch("<h3(%s[^>]*)>(.-)</h3%s*>()") do
    local body_attrs, start = html:match("^%s*<div(%s[^>]*)>()", after)
    if body_attrs and has_class(attributes, "tabletitle") and has_class(body_attrs, "tablebody")
        and summary_headings[clean(heading)] then
      local inner = balanced_block(html, "div", start)
      local body = inner and clean(inner)
      if body then sections[#sections + 1] = body end
    end
  end
  return #sections > 0 and table.concat(sections, "\n\n") or nil
end

local function tags_from(ctx, fields)
  local keys = { "ジャンル", "サブジャンル", "カテゴリ" }
  if ctx.settings.include_staff_tags then
    keys[#keys + 1] = "原画"
    keys[#keys + 1] = "シナリオ"
  end
  local tags, seen = {}, {}
  for _, key in ipairs(keys) do
    local value = (fields[key] or ""):gsub("</a>%s*(<a%f[%s>])", "</a>,%1")
    local text = arcadock.html.strip_tags(value):gsub("%[%s*一覧%s*%]", "")
      :gsub("、", ","):gsub("，", ","):gsub("／", "/")
    for part in text:gmatch("[^,/\r\n]+") do
      local tag = trim((part:gsub("%s+", " ")))
      if tag ~= "" and not seen[tag] then
        seen[tag] = true
        tags[#tags + 1] = tag
        if #tags == 16 then return tags end
      end
    end
  end
  return #tags > 0 and tags or nil
end

local function artwork(id, html, slots)
  local covers, samples = image_paths(html, id)
  local function source(url)
    return { url = url, headers = { Referer = detail_url(id) } }
  end
  local assets = {}
  for _, slot in ipairs(slots) do
    if slot == "cover_p" and (covers[1] or covers[2]) then
      assets[slot] = { source(covers[1] or covers[2]) }
      if covers[1] and covers[2] then assets[slot][2] = source(covers[2]) end
    elseif (slot == "hero" or slot == "cover_wide") and #samples > 0 then
      assets[slot] = {}
      for i, url in ipairs(samples) do assets[slot][i] = source(url) end
    end
  end
  return next(assets) and assets or nil
end

function M.fetch(ctx, req)
  local id = req.id:match("^%d+$")
  if not id then error("无效的 Getchu ID，必须为纯数字") end
  local html, original, fields = detail(id)
  local brand = clean_brand(fields["ブランド"])
  local date = clean(fields["発売日"])
  local year, month, day = (date or ""):match("^(%d%d%d%d)/(%d%d)/(%d%d)%f[^%d]")
  return {
    external_id = id,
    metadata = {
      title = title_for(ctx, original), original_title = original, developers = brand and { brand } or nil,
      release_date = year and (year .. "-" .. month .. "-" .. day) or date,
      summary = summary_from(html), tags = tags_from(ctx, fields),
    },
    assets = req.want_artwork and artwork(id, html, req.slots) or nil,
  }
end

function M.test()
  local response = request(search_url .. "pc_soft&gc=gc")
  if response.status ~= 200 then
    return { ok = false, message = "Getchu 请求失败（HTTP " .. response.status .. "）" }
  end
  local html = decode(response)
  if not search_list(html) and is_age_gate(html) then return { ok = false, message = gate_error } end
  return { ok = true, message = "Getchu 连接正常" }
end

return M
