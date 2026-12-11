- `DECISION_CALL` of the PROC 2.0.0 draft. A definition is refused at load
  (rule D6) when a call's input or output map, its required inputs or its
  `result_variable` do not match the signature of the module it names, or
  when a library expression names no public definition of its type or a
  library with a required input no data requirement fills. A call is now
  evaluated once through the CDS evaluation service: its status finishes or
  fails the decision task, a failure with the coded reason the draft gives,
  its outputs set the mapped variables, and `result_variable` keeps the
  result's `uid`. The call records a `DECISION_EVENT` and one
  `CONTEXT_EVENT` per variable set. The TP cases cover D6 and E22.
