- A deployed A2b module with a `score` output is evaluated again for an EHR
  on new inputs under the service identity: a change or poll that touches
  one of its data requirements, or a new task execution of the EHR, leaves a
  durable mark in the new `reevaluation` table, and each scheduler tick
  evaluates the marked modules, records each refusal code with the result
  and keeps the result as the subject's decision record. A score is held
  while an input was read absent, unknown or from a draft (`A-INPUTS`).
