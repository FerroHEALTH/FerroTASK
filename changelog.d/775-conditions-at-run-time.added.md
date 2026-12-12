- A running execution evaluates each task's `start.preconditions`, each
  `EXIT_SPEC.condition` and each `STATE_TRIGGER` among the start and exit
  events, when the item is reached and whenever a variable a condition reads
  changes (PROC 2.0.0 draft, "Availability", `EXIT_SPEC`, `STATE_TRIGGER`).
  Only `True` satisfies a condition. A false or unknown precondition keeps
  the task `planned`, and one over data that is not recorded raises a
  `data_absent` proposal. A `becomes_true` trigger occurs only when its
  condition changes to `True`. An enable, an exit or a trigger derived from
  patient data with `confirmation` `required` is proposed. `confirm_move`
  applies the proposal as the person's act and `reject_move` leaves it, and
  a proposal whose basis is gone or whose target ended is withdrawn.
