- The engine reads an `EXTERNAL_VARIABLE` through its populating call: a
  `QUERY_CALL` runs its stored query at its version with `ehr_id` bound to
  the EHR the value is read against, a non-decision `SYSTEM_CALL` goes
  through the system caller port, and the output is stored as a
  `CONTEXT_VALUE` with its `CONTEXT_EVENT`, sealed for an individual and
  scoped to the focused item execution in a group. A refused or failed call
  stores nothing and reports the upstream status.
