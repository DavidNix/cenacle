# Regional fulfillment

Our shop has outgrown its single warehouse. We want to add a second location
and route orders to the closest warehouse that can fulfill them.

Design the change before implementing it. The current store has one product
record per SKU. Existing orders can stay open across a deployment. Downstream
consumers read the fulfillment stream by sequence number.

Propose the smallest useful first release. Identify the data model, the
modules that change, the order of deployment, invariants to test and how to
back out safely. Call out decisions that require product input.
