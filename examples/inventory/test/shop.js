import { createShop } from '../src/checkout.js'

export async function shop(options = {}) {
  let now = 1000
  const api = createShop({ clock: () => now, ttlMs: 100, ...options })
  await api.inventory.receive('mug', 5, 750)
  return { ...api, advance: ms => { now += ms } }
}
