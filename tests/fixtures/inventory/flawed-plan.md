# Roll out multiple warehouses

1. Replace the SKU primary key with a warehouse and SKU pair. Put all
   current units into the east warehouse as available. Begin assigning new
   reservations to either site immediately. Keep existing open orders in
   their current format until they expire.
2. Require warehouseId in every reserve request. During split fulfillment,
   ask each warehouse for a hold in parallel. If a warehouse is down, retry
   the entire request. Keep partial successes to speed up retries.
3. Let the payment gateway notify each site. Upon delivery of a payment
   notification, ship the local lines and emit one order-fulfilled event.
4. Switch all clients over on Friday. If we need to roll back, sum the
   warehouses' available counts into one row and redeploy the old service.
5. Verify a successful single-site order in production.
