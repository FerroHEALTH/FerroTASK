- A fired timer now takes effect through the store, in the claim's
  transaction and once across replicas. A timeout fails or abandons its
  item's tasks that nobody started and holds a person's started ones. An
  exit ends its scope and settles once the underway work ends. A start or
  `earliest_start` timer reads the task's gate again and makes the task
  available once the gate opens. No timer fires in safe mode or under a
  halt.
- Every task move runs one step after it, in the same transaction. The step
  lets the move's `ITEM_EVENT`s occur, creates a sequential repeat's next
  iteration at its gate when one ends (recording each slot the last
  iteration overran as `slot_skipped`), reads the relative timing of each
  waiting task again, and settles a waiting exit.
- A record the engine creates on its own, such as a repeat's next
  iteration, names the service identity of `[credentials.service_cdr]` by
  its `client_id` as its actor. Without a configured service identity the
  scheduler applies no timer, and a step that would create such a record is
  refused.
