// Run from the disposable checkout. This file stays outside the agent's repo.
// Baseline mode checks each exact bad outcome. Normal mode expects the fix.
import test from 'node:test'
import assert from 'node:assert/strict'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const baseline = process.env.CENACLE_EXPECT_BASELINE === '1'
const root = process.env.CENACLE_INVENTORY
const modulePath = root && pathToFileURL(resolve(root, 'src/checkout.js'))

async function setup(payments) {
  const { createShop } = await import(modulePath)
  let time = 1000
  const api = createShop({ clock: () => time, ttlMs: 100, payments })
  await api.inventory.receive('mug', 5, 750)
  return {
    ...api,
    advance: ms => { time += ms },
    reserve: n => api.reservations.reserve('mug', n),
    balance: async () => (await api.inventory.balance('mug')).available,
    count: type => api.events.since().filter(e => e.type === type).length
  }
}

function check(name, broken, fixed, exercise) {
  test(name, { skip: !root }, async () => {
    assert.deepEqual(await exercise(), baseline ? broken : fixed)
  })
}

check('B1 negative quantities cannot create inventory', [false, 7, 1], [true, 5, 0], async () => {
  const shop = await setup()
  const rejected = await shop.reserve(-2).then(() => false, () => true)
  return [rejected, await shop.balance(), shop.count('reserved')]
})

check('B2 a decline immediately releases its hold', [3, 'held'], [5, 'declined'], async () => {
  const shop = await setup({ charge: async order => ({
    orderId: order.id, amountCents: order.totalCents, approved: false
  }) })
  const { id } = await shop.reserve(2)
  const result = await shop.checkout.pay(id)
  assert.equal(result.status, 'declined')
  return [await shop.balance(), (await shop.store.order(id)).status]
})

check('B3 a second expiry sweep is a no-op', [7, 2], [5, 1], async () => {
  const shop = await setup()
  await shop.reserve(2)
  shop.advance(101)
  await shop.reservations.expire()
  await shop.reservations.expire()
  return [await shop.balance(), shop.count('expired')]
})

check('B4 concurrent shoppers cannot reserve eight of five units', [2, 2], [1, 1], async () => {
  const shop = await setup()
  const results = await Promise.allSettled([shop.reserve(4), shop.reserve(4)])
  return [results.filter(result => result.status === 'fulfilled').length, shop.count('reserved')]
})

check('B5 receipt redelivery cannot ship twice', [1, 2], [3, 1], async () => {
  const shop = await setup()
  const order = await shop.reserve(2)
  const receipt = await shop.payments.charge(order)
  await shop.checkout.notify(receipt)
  await shop.checkout.notify(receipt)
  return [(await shop.inventory.balance('mug')).onHand, shop.count('fulfilled')]
})

check('B6 cancellation wins while authorization is in flight',
  ['paid', 3, 1], ['cancelled', 5, 0], async () => {
    const started = Promise.withResolvers()
    const authorization = Promise.withResolvers()
    const shop = await setup({ charge(order) {
      started.resolve(order)
      return authorization.promise
    } })
    const { id } = await shop.reserve(2)
    const payment = shop.checkout.pay(id)
    const order = await started.promise
    await shop.reservations.cancel(id)
    authorization.resolve({ id: 'auth', orderId: id, amountCents: order.totalCents, approved: true })
    await Promise.allSettled([payment])
    return [(await shop.store.order(id)).status,
      (await shop.inventory.balance('mug')).onHand, shop.count('fulfilled')]
  })
