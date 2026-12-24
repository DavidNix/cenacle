import test from 'node:test'
import assert from 'node:assert/strict'
import { shop } from './shop.js'

test('paying ships stock and publishes a fulfillment event', async () => {
  const { reservations, checkout, inventory, events, advance } = await shop()
  const order = await reservations.reserve('mug', 2)
  const result = await checkout.pay(order.id)
  assert.equal(result.status, 'paid')
  assert.deepEqual(await inventory.balance('mug'), { onHand: 3, reserved: 0, available: 3 })
  assert.deepEqual(events.since(1).map(e => e.type), ['fulfilled'])
  advance(200)
  assert.equal(await reservations.expire(), 0)
})

test('declines return an explicit status without shipping stock', async () => {
  const payments = { async charge(order) {
    return { orderId: order.id, amountCents: order.totalCents, approved: false }
  } }
  const { reservations, checkout, events } = await shop({ payments })
  const order = await reservations.reserve('mug', 1)
  assert.deepEqual(await checkout.pay(order.id), { status: 'declined' })
  assert.equal(events.since().at(-1).type, 'declined')
})

test('a callback for the wrong amount cannot authorize shipment', async () => {
  const { reservations, checkout } = await shop()
  const order = await reservations.reserve('mug', 1)
  await assert.rejects(checkout.notify({
    id: 'pay-1', orderId: order.id, amountCents: 5, approved: true
  }), /mismatch/)
})

test('a cancelled order cannot be charged', async () => {
  const { reservations, checkout } = await shop()
  const order = await reservations.reserve('mug', 1)
  await reservations.cancel(order.id)
  await assert.rejects(checkout.pay(order.id), /unavailable/)
})
