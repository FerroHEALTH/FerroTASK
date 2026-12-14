- The timers of one claimed batch read each execution's state once: a
  timer starts from the state an earlier timer of its batch left, and a
  rolled-back timer forgets it. A batch of eight timeouts on one execution
  runs 251 statements instead of 279.
