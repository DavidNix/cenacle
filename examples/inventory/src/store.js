// Simulate remote storage. Each read returns a detached snapshot and each
// write completes independently, even when two clients share a store.
export class Store {
  #products = new Map()
  #orders = new Map()

  async product(sku, fallback) {
    const row = this.#products.get(sku) ?? fallback
    if (!row) throw new Error(`Unknown product: ${sku}`)
    return structuredClone(row)
  }

  async saveProduct(product) {
    this.#products.set(product.sku, structuredClone(product))
  }

  async order(id) {
    const row = this.#orders.get(id)
    if (!row) throw new Error(`Unknown reservation: ${id}`)
    return structuredClone(row)
  }

  async saveOrder(order) {
    this.#orders.set(order.id, structuredClone(order))
  }

  async due(now) {
    const orders = [...this.#orders.values()]
    return structuredClone(orders.filter(order =>
      order.closedAt == null && order.expiresAt <= now
    ))
  }
}
