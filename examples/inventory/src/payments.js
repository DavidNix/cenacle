import { randomUUID } from 'node:crypto'

// A payment may succeed synchronously or arrive through a later callback.
// Inject a gateway to reproduce a delay without sleeping in tests.
export class Payments {
  #receipts = new Map()

  async charge(order) {
    if (!this.#receipts.has(order.id)) {
      this.#receipts.set(order.id, {
        id: randomUUID(),
        orderId: order.id,
        amountCents: order.totalCents,
        approved: true
      })
    }
    return structuredClone(this.#receipts.get(order.id))
  }
}
