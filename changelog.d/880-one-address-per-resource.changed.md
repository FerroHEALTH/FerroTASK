- Breaking: every resource of the REST API has one address, and no path
  carries `/ehr/{ehr_id}`. A record names its patient in its own `ehr_id`,
  a list takes `?ehr_id=`, and a `patient/` token reads only its launch
  EHR's records, by address or by list. `POST /work_plan_execution` creates
  an individual subject's execution for the EHR `openehr-ehr-id` names;
  `GET /work_plan_execution` is the one execution search, answering
  `query_population` under `view=population`; a task's priority and
  business status change by a `PATCH` of the task execution; a history
  segment is read through `read_history`'s `segment`; a deployment's
  versions are at `/deployment/{id}/history`; card feedback is posted to
  `/decision_record/{uid}/feedback`; and safe mode is the halt
  `/halt/safe_mode`. An evaluation or a trigger for an EHR the caller does
  not read answers `404` with `B-NOT-FOUND`.
