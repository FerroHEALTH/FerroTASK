- The REST API under `/api/v1`, described by its OpenAPI 3.1 document
  (`app/ferrotask-server/openapi.json`), which a test holds equal to the
  routes the router serves: `POST /artefacts` loads a PROC 2.0.0 definition
  checked against the draft's definition rules, with each ADL 1.4 template
  it names fetched from the CDR, `POST /artefacts/$validate` answers every
  refusal, `GET /artefacts/{content_hash}` reads one, `POST /deployments`
  deploys an approved work plan with its stored queries, `POST /executions`,
  `POST /executions/{uid}/$activate`, `GET /executions/{uid}` and
  `GET /executions/{uid}/history` create, activate and read an execution,
  and `GET /tasks/{uid}` and `POST /tasks/{uid}/$transition` read a task
  with its row version as its `ETag` and move it with `If-Match`. Every
  refusal is an RFC 9457 problem, and a record of a patient whose EHR the
  caller does not read answers `404`.
