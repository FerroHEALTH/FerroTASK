- A task transition through the REST API reads the task and the state of
  its execution once: the store's unit starts from the route's read, so a
  `commence` at 16 or at 64 tasks runs 31 statements in place of 37, held
  by the `http_transition` count gate.
