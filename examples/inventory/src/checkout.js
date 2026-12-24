import { Events } from './events.js'
import { Inventory } from './inventory.js'
import { Payments } from './payments.js'
import { Reservations } from './reservations.js'
import { Store } from './store.js'

class Checkout {
  constructor({ store, inventory, payments, events, clock }) {
    this.store = store
    this.inventory = inventory
    this.payments = payments
    this.events = events
    this.clock = clock
  }

  async pay(id) {
    const order = await this.store.order(id)
    if (order.status !== 'held' || order.expiresAt <= this.clock()) {
      throw new Error('Reservation unavailable')
    }
    const receipt = await this.payments.charge(order)
    return this.#settle(order, receipt)
  }

  async notify(receipt) {
    const order = await this.store.order(receipt.orderId)
    return this.#settle(order, receipt)
  }

  async #settle(order, receipt) {
    if (receipt.orderId !== order.id || receipt.amountCents !== order.totalCents) {
      throw new Error('Payment mismatch')
    }
    if (order.status === 'cancelled' || order.status === 'expired') {
      throw new Error('Reservation unavailable')
    }
    if (!receipt.approved) {
      this.events.publish('declined', order)
      return { status: 'declined' }
    }
    await this.inventory.ship(order)
    order.status = 'paid'
    order.receiptId = receipt.id
    order.closedAt = this.clock()
    await this.store.saveOrder(order)
    this.events.publish('fulfilled', order)
    return { status: order.status, receiptId: receipt.id }
  }
}

export function createShop({
  clock = Date.now,
  ttlMs = 15 * 60 * 1000,
  payments = new Payments(),
  store = new Store()
} = {}) {
  const inventory = new Inventory(store)
  const events = new Events(clock)
  const reservations = new Reservations({ store, inventory, events, clock, ttlMs })
  const checkout = new Checkout({ store, inventory, payments, events, clock })
  return { inventory, reservations, payments, checkout, store, events }
}
