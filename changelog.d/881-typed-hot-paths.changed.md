- Execution records kept in the clear are stored as `json` instead of
  `jsonb`, so they read back in the order they were written and decode
  straight to their type, without first being read into a JSON tree. With
  fewer copies on the way, activating 64 parallel tasks makes 33,993
  allocations instead of 50,453, and a commence plus a finish of one of
  them 3,041 instead of 4,336. An HTTP transition answers from the task it
  wrote, running 27 statements instead of 31. A canonical composition is
  committed without being copied, and settings and journal entries are
  written without a string round trip.
