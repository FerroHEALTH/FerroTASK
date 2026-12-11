- A reached item arms its timers in its own scope (PROC 2.0.0 draft,
  "Timing and events"). Each `DURATION_EVENT`, `TIMELINE_EVENT` and
  `CLOCK_EVENT` of its `start` and `exit`, and its `TIMEOUT_SPEC`, is due
  at the instant the draft gives in the execution's zone, and a timeout
  sets the item's `due_time`. A start timer that fires counts as its event
  occurring and makes the waiting task available once every condition
  holds. A timeout fails or abandons the open tasks of its item, holds a
  person's started task, ends a callback wait with a cancellation, or with
  `notify` leaves the item open and names who to notify. `RELATED_TIMING`
  sets `earliest_start` and `due_time` by the draft's table, across a
  daylight saving change, and a `before_*` relation whose point is not
  planned is checked when the point occurs, with `timing_violated`.
  Activation through the store arms the timers of what it reaches. The
  E12, E13, E18 and E25 conformance cases replace their pending lines.
