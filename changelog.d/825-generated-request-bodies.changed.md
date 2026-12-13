- The REST API reads `CREATE_WORK_PLAN_EXECUTION`, `PARAMETER_VALUE`,
  `UPDATE_EXECUTION_STATUS`, `UPDATE_NOTIFICATION`, `UPDATE_BRANCH_CHOICE`,
  `UPDATE_PROPOSAL_DECISION` and `CHANGE_SET` with its members through the
  classes `openehr-proc` 0.15.0 generates from the PROC 2.0.0 draft, and
  answers `EXECUTION_TREE` and `WORKLIST_RESULT` through them. Each body may
  carry its `_type`. A change set with no member is refused `400` with
  `P-REQUEST`, since the class reads a non-empty list, and one naming its
  `uid`, `actor`, `time` or a member's `result` is refused `422`. A
  replacement takes no coded reason, as the draft gives it none. The
  `openehr-*` crates move to 0.15.0, whose evaluation results carry the
  request's `context`.
