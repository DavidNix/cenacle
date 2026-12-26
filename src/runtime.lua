-- Only this dispatcher sees load. Configs and modules share a separate
-- environment. A fresh instance runs the hooks for each selected agent.
local action, data = ...
if action == "input" then return selected.input(data) end
if action == "output" then return selected.output(data) end
if action == "select" then
  selected = roster[data.kind][data.key]
  return
end

local env = {
  workspace = data.workspace or {},
  assert = assert, error = error, ipairs = ipairs, next = next, pairs = pairs,
  select = select, tonumber = tonumber, tostring = tostring, type = type,
  string = string, table = table,
}
-- Factories see the user's options before they turn into command strings.
-- Their schemas belong in the command modules.
function env.check_options(opts, schema)
  assert(type(opts) == "table", "expected an options table")
  for name, value in pairs(opts) do
    local expected = schema[name]
    if not expected then error("unknown option " .. tostring(name), 2) end
    if type(value) ~= expected then
      error("option " .. name .. " must be a " .. expected, 2)
    end
  end
end

local function evaluate(source, path)
  local chunk, err = load(source, "@" .. path, "t", env)
  if not chunk then error(err, 0) end
  return chunk()
end

local modules, cache, loading = data.modules, {}, {}
function env.require(name)
  assert(type(name) == "string", "expected a module name")
  if cache[name] ~= nil then return cache[name] end
  local source = assert(modules[name], "unknown command module " .. name .. " (expected commands.<name> from commands/<name>.lua)")
  assert(not loading[name], "circular require of " .. name)
  loading[name] = true
  local result = evaluate(source, name)
  assert(result ~= nil, "missing return value from " .. name)
  cache[name], loading[name] = result, nil
  return result
end

-- Keep closures and their upvalues in Lua. Only JSON-compatible fields
-- and hook presence cross the boundary for validation and previews.
local config = evaluate(data.source, data.path)
assert(type(config) == "table", "config must return a table")
roster = {}
local metadata = {}
for kind, task in pairs(config) do
  assert(type(task) == "table", "expected a table of agents for " .. tostring(kind))
  -- Both forms use the original keys to look up hook closures. A keyed
  -- agent named "agents" with its own command is still an ordinary entry.
  local group, entries = task, {}
  metadata[kind] = { agents = entries }
  if type(task.agents) == "table" and type(task.agents.command) ~= "string" then
    group = task.agents
    for key, value in pairs(task) do
      if key ~= "agents" then metadata[kind][key] = value end
    end
  end
  roster[kind] = group
  for key, entry in pairs(group) do
    if entry == false then
      entries[key] = false
    else
      local where = tostring(kind) .. "." .. tostring(key)
      if type(key) == "number" then
        where = tostring(kind) .. "[" .. tostring(key) .. "]"
      end
      assert(type(entry) == "table", "expected a table for " .. where)
      if type(entry.name) == "string" then
        where = where .. " (" .. entry.name .. ")"
      end
      local fields = {}
      for name, value in pairs(entry) do
        if name == "input" or name == "output" then
          assert(type(value) == "function", where .. "." .. name .. " must be a function")
          fields[name] = true
        else
          fields[name] = value
        end
      end
      entries[key] = fields
    end
  end
end
return metadata
