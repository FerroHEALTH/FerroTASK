- Exits and the interruption of underway work (PROC 2.0.0 draft,
  `EXIT_SPEC` and "Interruption of underway work"). An exit cancels the
  work nobody started in the exited item's scope, or abandons it for
  outcome `abandoned`. With `interrupting`, it holds a person's started
  task through a `HOLD` and cancels a callback wait at once with a
  cancellation to its target; without it, started work is left to
  finish. The exited group or task plan takes its outcome once no task of
  its scope is open, with a `STRUCTURE_EVENT` of kind `exited`, and an exit
  armed on a task plan ends the whole plan. The E9 conformance cases
  replace their pending line.
