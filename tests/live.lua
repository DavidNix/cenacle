-- The runner copies the three modules from the skill reference beside this file.
local codex = require("harnesses.codex")
local agy = require("harnesses.agy")
local opencode = require("harnesses.opencode")

local panel = {
  codex = codex { model = "gpt-6-luna", effort = "low" },
  agy = agy { model = "gemini-helium-low" },
  opencode = opencode { model = "nixlab-large/nixlab/large1#low", standalone = true },
}
return {
  plan = panel,
  review = panel,
  build = {
    codex = codex { model = "gpt-6-luna", effort = "low", sandbox = "workspace-write" },
  },
}
