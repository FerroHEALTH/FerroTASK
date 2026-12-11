- A watched external variable is read again when a matching change is
  pending or its newest entry passes its requirement's `currency`: the read
  goes through its populating call, stores the value with its
  `CONTEXT_EVENT`, settles the pending re-reads it answers and marks when
  the newest entry becomes stale, and only the armed conditions that read
  the variable are re-evaluated. A re-read that fails keeps its pending row
  for the next pass and stores nothing.
