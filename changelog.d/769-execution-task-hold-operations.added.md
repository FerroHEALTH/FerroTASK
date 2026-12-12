- The engine and store paths of the PROC 2.0.0 draft's `suspend_execution`,
  `resume_execution`, `mark_execution_in_error`, `notify`,
  `set_business_status`, `set_priority` and `acknowledge_hold`, of
  `create_execution` for several subjects at once, and of `retry` and
  `add_discretionary_item` under the row version their caller read, with a
  discretionary item's `applicability` evaluated. No timer of a suspended
  execution fires and no task of it is enabled until it resumes. The `roles`
  runtime setting names the `assigner` and `record_corrector` claims, the
  draft's rights to assign and reassign tasks and to correct records.
