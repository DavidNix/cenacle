import test from 'node:test'
import assert from 'node:assert/strict'
import { shop } from './shop.js'

test('deliveries add to the current stock without changing existing quotes', async () => {
  const { inventory, reservations } = await shop()
  const order = await reservations.reserve('mug', 2)
  await inventory.receive('mug', 3, 900)
  assert.equal(order.totalCents, 1500)
  assert.deepEqual(await inventory.balance('mug'), { onHand: 8, reserved: 2, available: 6 })
  assert.equal((await reservations.reserve('mug', 1)).totalCents, 900)
})

test('an unavailable product cannot be reserved', async () => {
  const { reservations } = await shop()
  await assert.rejects(reservations.reserve('teapot', 1), /Unknown product/)
})

test('reject zero, fractional and excessive quantities', async () => {
  const { reservations, inventory } = await shop()
  for (const quantity of [0, 1.5, 6]) {
    await assert.rejects(reservations.reserve('mug', quantity))
  }
  assert.equal((await inventory.balance('mug')).available, 5)
})
