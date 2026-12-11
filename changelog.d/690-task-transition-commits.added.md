- A performer's `transition` of a task runs through the store in one
  transaction with its `TASK_TRANSITION_EVENT`, under the row version the
  caller read: the verb is checked against the PROC 2.0.0 lifecycle table,
  `start_early` against the item's `start.override`, `cancel` against
  `required`, `release` and `mark_in_error` against the caller's rights,
  and a move that ends a held task releases its hold.
- A task that commits to an EHR can commit its performer's FLAT document
  inside the performer's own request: every entry carries the commit key of
  its task execution in `ENTRY.workflow_id`, the CDR is asked for the key
  before the write, and the move is recorded only after the CDR holds the
  composition. The committed entries are placed in the task's patient's EHR
  and recorded in `TASK_EXECUTION.entries` and
  `TASK_TRANSITION_EVENT.entries`.
- A system task's output is written as a commit point under the commit key
  of its task execution, for the commit lane to commit under the service
  identity.
