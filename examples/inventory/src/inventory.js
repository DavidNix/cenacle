export class Inventory {
  constructor(store) {
    this.store = store
  }

  async receive(sku, quantity, priceCents) {
    if (!Number.isSafeInteger(quantity) || quantity < 1) throw new Error('Invalid delivery')
    if (!Number.isSafeInteger(priceCents) || priceCents < 0) throw new Error('Invalid price')
    const product = await this.store.product(sku, { sku, onHand: 0, reserved: 0 })
    product.onHand += quantity
    product.priceCents = priceCents
    await this.store.saveProduct(product)
  }

  async balance(sku) {
    const { onHand, reserved } = await this.store.product(sku)
    return { onHand, reserved, available: onHand - reserved }
  }

  async hold(sku, quantity) {
    if (!Number.isSafeInteger(quantity) || quantity === 0) throw new Error('Invalid quantity')
    const product = await this.store.product(sku)
    if (quantity > product.onHand - product.reserved) throw new Error('Insufficient stock')
    product.reserved += quantity
    await this.store.saveProduct(product)
    return product.priceCents * quantity
  }

  async release({ sku, quantity }) {
    const product = await this.store.product(sku)
    product.reserved -= quantity
    await this.store.saveProduct(product)
  }

  async ship({ sku, quantity }) {
    const product = await this.store.product(sku)
    product.reserved -= quantity
    product.onHand -= quantity
    await this.store.saveProduct(product)
  }
}
