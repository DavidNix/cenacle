#!/usr/bin/env node
// Offline substitute for the three CLIs. Each executable gets its own name.
// Only the stand-in knows where the previous turn's marker was saved.
const assert = require('node:assert/strict')
const { randomUUID } = require('node:crypto')
const fs = require('node:fs')
const path = require('node:path')

const name = path.basename(process.argv[1])
const args = process.argv.slice(2)
const models = {
  agy: 'gemini-helium-low',
  codex: 'gpt-6-luna',
  opencode: 'nixlab-large/nixlab/large1#low'
}
assert.ok(args.includes('--model'))
assert.equal(args[args.indexOf('--model') + 1], models[name])
const stdin = fs.readFileSync(0, 'utf8')
const prompt = name === 'agy' ? JSON.parse(stdin).message.content : stdin
const isolated = prompt.includes('Critique only.')
const writing = args.includes('workspace-write')
if (name === 'codex') {
  assert.equal(args[args.indexOf('--effort') + 1], 'low')
  assert.ok(args.includes(writing ? 'workspace-write' : 'read-only'))
} else {
  assert.equal(args[args.indexOf(name === 'agy' ? '--mode' : '--agent') + 1], 'plan')
}
assert.equal(fs.existsSync('src/checkout.js'), !isolated)
assert.ok(!fs.existsSync('ground-truth.yaml'))
const flag = { codex: 'resume', agy: '--conversation', opencode: '--session' }[name]
const index = args.indexOf(flag)
const resumed = index !== -1
const idArgument = name === 'codex' ? args.at(-2) : args[index + 1]
const sid = resumed ? idArgument : randomUUID()
const file = path.join(process.env.FAKE_SESSIONS, name + '-' + sid)
let answer
if (resumed) {
  const state = JSON.parse(fs.readFileSync(file))
  assert.ok(!prompt.includes(state.marker), 'follow-up leaked the recall marker')
  state.turn++
  assert.ok(prompt.includes(['', '', 'API', 'unavailable', 'consolidated'][state.turn]))
  fs.writeFileSync(file, JSON.stringify(state))
  answer = state.marker + ' Keep allocations in a separate table.'
} else if (writing) {
  assert.ok(prompt.includes('negative'))
  const file = 'src/inventory.js'
  fs.writeFileSync(file, fs.readFileSync(file, 'utf8').replace('quantity === 0', 'quantity < 1'))
  answer = 'Reject nonpositive quantities.'
} else if (isolated) {
  assert.ok(prompt.includes('Require warehouseId'))
  answer = 'Requiring warehouseId breaks existing clients.'
} else if (prompt.includes('+++ b/src/checkout.js')) {
  answer = 'Payment replay can ship twice.'
} else {
  const marker = prompt.match(/RECALL-[a-zA-Z0-9_-]+/)[0]
  fs.writeFileSync(file, JSON.stringify({ marker, turn: 1 }), { flag: 'wx' })
  answer = 'Add warehouse allocations to reservations.'
}
const emit = event => console.log(JSON.stringify(event))
if (name === 'codex') {
  emit({ type: 'thread.started', thread_id: sid })
  emit({ type: 'item.completed', item: { type: 'agent_message', text: answer } })
  emit({ type: 'turn.completed', usage: { input_tokens: 10 } })
} else if (name === 'agy') {
  emit({ event: 'init', conversation_id: sid })
  emit({ event: 'result', result: { conversation_id: sid, status: 'SUCCESS', response: answer } })
} else {
  emit({ type: 'text', sessionID: sid, part: { text: answer } })
}
