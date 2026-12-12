- A deployed A2b module with a `worklist_priority` output is evaluated again
  for an EHR on new inputs under the service identity: a change or poll that
  touches one of its data requirements, or a new task execution of the EHR,
  leaves a durable mark in the new `reevaluation` table, and each scheduler
  tick evaluates the marked modules, applies each present priority through the
  run-time checks, records each refusal code with the result, keeps the result
  as the subject's decision record and appends each act that ran to its chain
  as an `UNATTENDED_ACT_RECORD`. An act is held while an input was read absent,
  unknown or from a draft (`A-INPUTS`).
