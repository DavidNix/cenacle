#!/usr/bin/env node
// Offline protocol stand-in. Exercise real Git, without claiming to implement
// Antigravity's OS sandbox. Only a real Git diff reveals the removed marker.
const assert = require('node:assert/strict')
const { execFileSync } = require('node:child_process')
const { randomUUID } = require('node:crypto')
const fs = require('node:fs')
const path = require('node:path')
const args = process.argv.slice(2)
const flag = name => args[args.indexOf(name) + 1]
const prompt = JSON.parse(fs.readFileSync(0, 'utf8')).message.content
const preview = JSON.parse(process.env.NEON_PREVIEW)
const isBuild = preview.type === 'build'
const agentName = isBuild ? 'orchestrator' : 'neon'
const kind = prompt.includes('SECURITY-') ? 'security-review' : 'review'
const task = preview.tasks ? preview.tasks[kind] : preview
assert.deepEqual(['agy', ...args], task.agents[agentName].argv)
if (preview.tasks) {
  // Both processes must be running before either one finishes its review.
  fs.writeFileSync(path.join(process.env.HOME, kind), '')
  const peer = kind === 'review' ? 'security-review' : 'review'
  const ready = () => fs.existsSync(path.join(process.env.HOME, peer))
  const wait = new Int32Array(new SharedArrayBuffer(4))
  for (let i = 0; !ready() && i < 100; i++) Atomics.wait(wait, 0, 0, 50)
  assert(ready(), 'the second reviewer did not start concurrently')
}
const id = args.includes('--conversation') ? flag('--conversation') : randomUUID()
const state = path.join(process.env.HOME, id)
const emit = event => console.log(JSON.stringify(event))
emit({ event: 'init', conversation_id: id })
let response
if (prompt.includes('Critique only.')) {
  assert(!fs.existsSync('.git'))
  response = 'Step 1 discards unpaid orders before verifying the copy.'
} else if (isBuild) {
  const settings = JSON.parse(flag('--settings'))
  if (fs.statSync('.git').isFile()) {
    assert(settings.permissions?.allow?.includes('read_file(.git)'))
    fs.readFileSync('.git', 'utf8')
  }
  execFileSync('git', ['diff', '--', 'bill.js'], { encoding: 'utf8' })
  fs.writeFileSync('bill.js', 'export const total = (n, price) => n * price\n')
  response = 'Fixed bill.js'
} else {
  const git = (...args) => execFileSync('git', args, { encoding: 'utf8' })
  const diff = git('diff', '--', 'bill.js')
  const removed = diff.match(/^-.*(OLD-[a-f0-9]+)/m)[1]
  const added = diff.match(/^\+.*(NEW-[a-f0-9]+)/m)[1]
  const label = prompt.match(/(PLAN|REVIEW|SECURITY)-[a-f0-9]+/)?.[0]
  if (!args.includes('--conversation')) fs.writeFileSync(state, label, { flag: 'wx' })
  const saved = fs.readFileSync(state, 'utf8')
  response = [saved, removed, added].join(' ')
}
emit({ event: 'result', result: { status: 'SUCCESS', response, conversation_id: id } })
