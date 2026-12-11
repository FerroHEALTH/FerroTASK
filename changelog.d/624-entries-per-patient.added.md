- The engine refuses a commit and a callback's entries for any EHR other
  than the one the task's entries belong to (PROC 2.0.0 draft, "Group
  subjects", `TASK_EXECUTION.Inv_entries_per_patient`): the execution's EHR
  for an individual subject, and in a group-subject execution the EHR of
  the task's patient focus or of its nearest focused enclosing item. Each
  entry is checked by reading its composition version in that EHR from the
  CDR, and a refused commit or callback stores nothing. The E10 conformance
  cases replace its pending line.
