-- The runner copies the three modules from the skill reference beside this file.
local codex = require("commands.codex")
local agy = require("commands.agy")
local opencode = require("commands.opencode")

local helium = agy { name = "helium", model = "gemini-helium-low" }
local luna = codex { name = "luna", model = "gpt-6-luna", effort = "low" }
local nixlab = opencode {
  name = "nixlab", model = "nixlab-large/nixlab/large1#low", standalone = true,
}

return {
  plan = { helium, luna, nixlab },
  review = { helium, luna, nixlab },
  build = {
    codex {
      name = "luna", model = "gpt-6-luna", effort = "low",
      sandbox = "workspace-write", concurrency = "exclusive",
    },
  },
}
