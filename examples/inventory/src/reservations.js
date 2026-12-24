import { randomUUID } from 'node:crypto'

export class Reservations {
  constructor({ store, inventory, events, clock, ttlMs }) {
    this.store = store
    this.inventory = inventory
    this.events = events
    this.clock = clock
    this.ttlMs = ttlMs
  }

  async reserve(sku, quantity) {
    const totalCents = await this.inventory.hold(sku, quantity)
    const order = {
      id: randomUUID(), sku, quantity, totalCents,
      status: 'held', expiresAt: this.clock() + this.ttlMs
    }
    await this.store.saveOrder(order)
    this.events.publish('reserved', order)
    return order
  }

  async cancel(id) {
    const order = await this.store.order(id)
    if (order.status !== 'held') throw new Error('Reservation already closed')
    await this.inventory.release(order)
    order.status = 'cancelled'
    order.closedAt = this.clock()
    await this.store.saveOrder(order)
    this.events.publish('cancelled', order)
  }

  async expire() {
    const due = await this.store.due(this.clock())
    for (const order of due) {
      await this.inventory.release(order)
      order.status = 'expired'
      await this.store.saveOrder(order)
      this.events.publish('expired', order)
    }
    return due.length
  }
}
