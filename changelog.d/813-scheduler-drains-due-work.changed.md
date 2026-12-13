- `serve`'s scheduler starts the next tick at once while a tick stops at
  its limit of 256 timers, and waits for the next 2-second tick only once
  the due timers and holds are drained. A timer's effect makes no CDR call
  while its claim's transaction is open: a call it has no answer for
  defers the timer, the scheduler makes the call after the commit and
  claims the timer again. The subject keys of a batch open in one
  statement.
