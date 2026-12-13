- `read_history` answers each event with the JSON its history row stores,
  with no decode and no re-encode, and an opened event's plaintext stays in
  its zeroizing buffer until it is written. A task's transition through
  the REST API reads the task once per request, and the groups a task's
  patient is resolved through are read with no task row decoded.
