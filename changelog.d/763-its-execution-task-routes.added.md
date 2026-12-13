- The REST API's execution, task, group, proposal, hold, worklist and
  change set routes on the ITS-REST binding under
  `/ferrotask/rest/openehr/v1`. A work plan execution takes every status
  move of the draft's table as a `POST` of `UPDATE_EXECUTION_STATUS`
  (`activate`, `suspend_execution`, `resume_execution`, `cancel_execution`,
  `abandon_execution`, `mark_execution_in_error` for a caller with the
  record corrector role), a `PUT` that changes `based_on`, `encounter` and
  `timeline_origin`, a replacement by `POST` with `replaces` under
  `If-Match` on the old execution, and a notification. A task execution
  takes an allocation, a retry by `POST /task_execution` with `retry_of`,
  and a `PATCH` of its priority or business status, a `null` priority
  clearing a clinician's pin. A group execution is read and takes a
  discretionary item; a choice group takes `branch_choice`; a proposal is
  read and decided; a hold is read and acknowledged, with an optional
  comment. `GET /work_plan_execution` is the one execution search, with
  the filter's members and `ehr_id` as parameters, answering
  `list_executions` or, with `view=population`, `query_population`;
  `query_worklist` takes `GET` with parameters and `POST` of the filter,
  each with `offset` and `fetch`; `read_history` takes `from_sequence`,
  `to_sequence` and `segment`, and a task plan execution is read by uid. `POST /change_set` applies
  `create_execution` for several subjects, `bulk_transition` and
  `bulk_assign` all or none and keeps the set at `/change_set/{uid}`, each
  member sealed under its execution's subject key and removed by an
  erasure. Each refusal carries the draft's code (`P-REQUIRED`,
  `P-OWNER`, `P-NOT-OPEN`, `P-MAX`, `P-RETRY`, `P-CONCEPT`, `P-CAUSE`,
  `P-DECIDER`, `P-FROM`, `P-RIGHT`, `P-PERFORMER`, `P-COORDINATION`,
  `P-OFFERED` and the rest).
