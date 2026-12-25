-- Add named entries to each task type. Only command is required.
-- Example: review = { second = { command = "my-agent --read-only" } }
-- Reuse a module in harnesses/<name>.lua with require("harnesses.<name>").
return {
  plan = {},
  review = {},
  build = {},
}
