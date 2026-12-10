- The execution store keeps the execution scopes of section 7.5. Leaving a
  scope leaves every scope inside it and disarms its timers and
  subscriptions in the same transaction, and nothing is armed in a left
  scope. Durable timers take effect exactly once across replicas and
  restarts: they are claimed by the database clock with
  `FOR UPDATE SKIP LOCKED` and fired in the claim's transaction. Clock
  times keep the zone they were armed in, customary times resolve through
  the deployment's table, and a deployment without a global work plan
  timeout is refused.
