- A sequential repeat creates its next iteration only when the previous
  one ends (PROC 2.0.0 draft, `REPEAT_SPEC`, "Iterations"). The new
  iteration takes the next `execution_number` and `iteration`, and its
  start is gated at its `earliest_start`. With `period` the gate is the
  later of `plus(start, period)` and the end of the previous iteration.
  With `schedule` it is the first schedule instant at or after that end,
  and the first iteration also starts at a schedule instant. Each slot an
  overrunning iteration passed is recorded as `slot_skipped`. `max_count`,
  `until` and `until_condition` end the repeat; an unknown
  `until_condition` defers the next iteration. The E26 conformance cases
  replace their pending line.
