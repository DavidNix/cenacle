-- Exercise all four Markdown recipes on the same tasks.
local codex = require("commands.codex")
local agy = require("commands.agy")
local opencode = require("commands.opencode")
local claude = require("commands.claude")

local function panel(instructions)
  return {
    codex { name = "codex", instructions = instructions },
    agy { name = "agy", instructions = instructions },
    opencode { name = "opencode", instructions = instructions },
    claude { name = "claude", instructions = instructions },
  }
end

return {
  plan = panel("You are an independent planner. Do not edit files. Propose steps, risks and verification checks."),
  review = panel("Review the code or diff for bugs, regressions and missing tests. Do not edit files."),
  build = {
    codex { name = "codex", sandbox = "workspace-write" },
    opencode { name = "opencode", agent = "build" },
  },
}
