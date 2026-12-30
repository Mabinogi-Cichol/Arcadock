local M = {}
local base_url = "https://hasheous.org"

local function normalize_crc(value)
  if type(value) == "string" and #value == 8 and value:match("^[0-9a-fA-F]+$") then
    return value:upper()
  end
end

local function extract_crc(ctx, query)
  return normalize_crc(query:match("^crc%s*[:=]%s*([0-9a-fA-F]+)$"))
    or normalize_crc(ctx.external_ids.hasheous)
    or normalize_crc(ctx.rom_file and ctx.rom_file.crc32)
end

local function lookup_by_crc(crc)
  local response = arcadock.http.get(
    base_url .. "/api/v1/Lookup/ByHash/crc/" .. crc .. "?returnAllSources=true",
    { allow_error = true, timeout_secs = 8 }
  )
  if response.status ~= 200 then return end
  local data = arcadock.json.decode(response.body, true)
  if type(data) == "table" and type(data.name) == "string" and data.name:find("%S") then
    return data
  end
end

local function find_attribute(data, name)
  if type(data.attributes) ~= "table" then return end
  for _, attribute in ipairs(data.attributes) do
    if type(attribute) == "table" and attribute.attributeName == name then return attribute end
  end
end

local function logo_url(data)
  local logo = find_attribute(data, "Logo")
  if not logo then return end
  if type(logo.link) == "string" and logo.link:sub(1, 1) == "/" then
    return base_url .. logo.link
  end
  if type(logo.value) == "string" and logo.value ~= "" then
    return base_url .. "/api/v1/images/" .. arcadock.encoding.percent_encode(logo.value)
  end
end

local function clean_markdown(value)
  if type(value) ~= "string" then return end
  local text = value:gsub("^#+[ \t]*", ""):gsub("(\n)#+[ \t]*", "%1"):gsub("%*", "")
  return text:match("^%s*(.-)%s*$")
end

function M.search(ctx, query)
  local crc = extract_crc(ctx, query)
  if not crc then return {} end
  local data = lookup_by_crc(crc)
  if not data then return {} end
  return { { id = crc, title = data.name, thumb_url = logo_url(data), confidence = 1 } }
end

function M.fetch(ctx, req)
  local crc = normalize_crc(req.id)
  if not crc then error("无效的 Hasheous CRC32") end
  local data = lookup_by_crc(crc)
  if not data then error("Hasheous 未找到对应 CRC32 的游戏") end

  local description = find_attribute(data, "AIDescription")
  local publisher = type(data.publisher) == "table" and data.publisher.name
  local metadata = {
    title = data.name,
    summary = clean_markdown(description and description.value),
    publishers = type(publisher) == "string" and publisher ~= "" and { publisher } or nil,
  }
  local assets = {}
  local logo = req.want_artwork and logo_url(data)
  if logo then
    for _, slot in ipairs(req.slots) do
      if slot == "cover_p" or slot == "logo" then assets[slot] = { logo } end
    end
  end
  return { external_id = crc, metadata = metadata, assets = next(assets) and assets or nil }
end

function M.test(ctx)
  local status = arcadock.http.get(base_url .. "/api/v1/Healthcheck", { allow_error = true, timeout_secs = 8 }).status
  if status == 200 then return { ok = true, message = "Hasheous 服务连接正常" } end
  return { ok = false, message = "Hasheous HTTP " .. status }
end

return M
