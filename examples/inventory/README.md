# Inventory

A small single-warehouse checkout service in JavaScript. It uses asynchronous
in-memory storage, a simulated payment gateway and an append-only event log.
Run `npm test` with Node.js 22 or newer. No installation or network required.

```js
import { createShop } from './src/checkout.js'

const { inventory, reservations, checkout, events } = createShop()
await inventory.receive('mug', 5, 750)
const order = await reservations.reserve('mug', 2)
await checkout.pay(order.id)
console.log(await inventory.balance('mug'))
console.log(events.since())
```

## Behavior

Quantities are positive whole units. Prices are integer cents. A reservation
locks the quoted price and holds stock for 15 minutes by default. Availability
is physical stock less outstanding holds. It must stay between zero and
physical stock for every SKU.

A successful payment ships the order once. The gateway may send the same
receipt again through `checkout.notify`. Cancellation, expiry and a declined
payment all release the hold. A closed order cannot ship later. The expiry
worker calls `reservations.expire()` periodically. Downstream consumers read
events using a sequence cursor.

Pass `clock`, `ttlMs`, `payments` or `store` to `createShop` for simulations.
The gateway's `charge(order)` promise can complete after another request.

## Try a council

In an agent with the Cenacle skill, ask it to plan the change in [PLAN.md](PLAN.md)
or review the checkout code against the behavior above. This is a teaching
repository with intentionally incomplete coverage. Use a disposable copy
when asking a builder to change code.
