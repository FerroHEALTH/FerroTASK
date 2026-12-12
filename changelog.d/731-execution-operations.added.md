- The execution operations of the REST API: `POST /executions` creates an
  execution for each of one or more subjects, all or none, and
  `POST /executions/{uid}/$update_execution`, `$suspend_execution`,
  `$resume_execution`, `$cancel_execution`, `$abandon_execution`,
  `$replace_execution`, `$mark_execution_in_error` and
  `POST /executions/{uid}/notification` run the PROC 2.0.0 draft's
  operations of those names. A suspension suspends each underway task of a
  person and holds every timer of the execution, and its resumption resumes
  those tasks, enables what is waiting and fires each timer that fell due.
  Marking an execution in error needs the new `record_corrector` claim of
  the `roles` runtime setting, which, with its `assigner` claim, names who
  holds the draft's rights to correct records and to assign tasks.
