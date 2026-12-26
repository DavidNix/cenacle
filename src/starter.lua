-- Each task lists named agents. Reuse one entry across tasks or give
-- the same name a different command for a different task.
-- local helper = { name = "helper", command = "my-agent --read-only" }
-- To guide the parent, use review = { skills = { "my-skill" }, agents = { helper } }.
-- An optional prompt string can provide extra guidance in the preview.
-- Set concurrency = "exclusive" when the agent must run alone.
-- Optional modules live in commands/<name>.lua. Use require("commands.<name>").
return {
  plan = {},
  review = {}, -- e.g. { helper }
  build = {},
}
