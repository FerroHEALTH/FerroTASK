- `query_worklist` of the PROC 2.0.0 draft under the caller's own access
  (`ferrotask_server::worklist`): every execution with an open task is located
  before a record opens, the CDR is asked under the caller's token whether it
  reads each EHR, once per EHR per query with 8 probes in flight, and only
  those records are opened, so a hidden task changes no count,
  page or order. Tasks are offered by ownership or by a `PERFORMER_SPEC` role
  the caller holds through the new `performers` list of the `roles` runtime
  setting, held to the `WORKLIST_FILTER` and ordered by priority, due time,
  available time and uid (rule W1). A pending proposal resting on patient data
  is offered only once its basis reads the same under the caller's token.
- A claim on a task still `available` lapses after the `claim_lapse_minutes`
  of the new `worklist` runtime setting (480 by default): a timer in the task's
  scope clears the owner, recorded as `released` with `source` `system`.
- `ferrotask-bench probe` measures the worklist's access probe against the
  seeded reference CDR.
