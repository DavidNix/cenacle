import test from 'node:test'
import assert from 'node:assert/strict'
import { shop } from './shop.js'

test('holds consume availability until cancelled', async () => {
  const { inventory, reservations } = await shop()
  const order = await reservations.reserve('mug', 4)
  await assert.rejects(reservations.reserve('mug', 2), /Insufficient stock/)
  await reservations.cancel(order.id)
  assert.equal((await inventory.balance('mug')).available, 5)
  await assert.rejects(reservations.cancel(order.id), /closed/)
})

test('expiry releases only orders that have reached their deadline', async () => {
  const { reservations, advance, inventory } = await shop()
  await reservations.reserve('mug', 2)
  advance(50)
  await reservations.reserve('mug', 1)
  advance(50)
  assert.equal(await reservations.expire(), 1)
  assert.equal((await inventory.balance('mug')).reserved, 1)
})

test('editing a returned record does not mutate durable state', async () => {
  const { store, reservations } = await shop()
  const order = await reservations.reserve('mug', 2)
  order.quantity = 12
  assert.equal((await store.order(order.id)).quantity, 2)
})
