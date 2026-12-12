- The REST API, an openEHR ITS-REST binding of the PROC 2.0.0 and CDS
  3.0.0 drafts under `/ferrotask/rest/openehr/v1` (each draft's chapter
  "REST binding (ITS)"), described by its OpenAPI 3.1 document
  (`app/ferrotask-server/openapi.json`), which a test holds equal to the
  routes the router serves. `POST /definition/proc` loads a PROC 2.0.0
  definition checked against the draft's definition rules, with each ADL
  1.4 template it names fetched from the CDR, `POST /definition/validation`
  answers its `VALIDATION_REPORT` and `GET /definition/proc/{definition_id}`
  reads one by its complete identifier. `POST /deployment` deploys an
  approved work plan with its stored queries, `PUT
  /deployment/{deployment_id}` writes its next version under `If-Match`, and
  `GET` reads the latest. `POST /ehr/{ehr_id}/work_plan_execution` creates
  an execution under its patient's EHR (`POST /work_plan_execution` for a
  group subject), `POST /work_plan_execution/{uid}/status` with
  `{"to_status": "active"}` activates it, and `GET /work_plan_execution/{uid}`,
  `.../history` and `.../history/{sequence}` read it. `GET
  /task_execution/{uid}` reads a task and `POST
  /task_execution/{uid}/transition` moves it with an `UPDATE_TASK_TRANSITION`.
  A record answers a strong `ETag`, `"<uid>::<row version>"`; a change
  names it in `If-Match`, compared by RFC 9110's strong comparison, and is
  refused `400` without one and `412` with the current tag for a stale one.
  An event `POST` answers `201` with the event's `Location` in the history,
  and `Prefer: return=minimal`, `identifier` or `representation` chooses
  the body. Every refusal carries ITS-REST's error body, `message`,
  `validationErrors` and `errors` coded in the `openehr_proc` or
  `openehr_cds` terminology, and a record of a patient whose EHR the caller
  does not read answers `404`.
