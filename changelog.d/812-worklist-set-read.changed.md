- `query_worklist` reads sets: the keys of the tasks the caller sees by role
  or ownership in one statement, the subject keys in one, and the filter,
  the draft's order, the count and the page in one, opening only the page's
  records and re-checking only the page's proposals. A call runs the same
  statements whatever the number of executions; at 2,160 executions it
  drops from 21,602 statements to a handful. Each task execution's row
  keeps the columns the worklist reads, among them an HMAC of its owner
  under a key derived from the key-encryption key, and an index on the
  task state serves the read.
