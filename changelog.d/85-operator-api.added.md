- The operator API under `/ferrotask/operator/v1`, described by
  `openapi-operator.json`: an operator lists the work plan executions, reads
  one with its task plan and item executions, and reads its history, with
  `user/admin-operator.r` and the operator role. No answer carries a patient
  identifier, a clinical value or a context value, and each view stores an
  access record naming the operator, the patient summary category and each
  EHR it showed, or answers `503` and shows nothing. The documents and every
  runtime settings group schema are the new `ferrotask-operator-api` crate,
  which links serde alone.
