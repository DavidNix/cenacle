export class Events {
  #entries = []

  constructor(clock) {
    this.clock = clock
  }

  publish(type, order) {
    this.#entries.push({
      sequence: this.#entries.length + 1,
      time: this.clock(),
      type,
      orderId: order.id,
      sku: order.sku,
      quantity: order.quantity
    })
  }

  since(sequence = 0) {
    return structuredClone(this.#entries.filter(event => event.sequence > sequence))
  }
}
