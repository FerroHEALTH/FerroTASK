- A task transition, a timer firing and every other store operation read the
  execution's records once per transaction and keep them as each step writes,
  so a transition runs the same number of SQL statements whatever the number
  of tasks in its execution: a `commence` at 64 tasks drops from 438
  statements to 25, and from 68 ms to 6 ms at p50 on the local bench.
