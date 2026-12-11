- The CDS 3.0.0 evaluation service (`evaluation`): `evaluate` refuses a
  request by the draft's request refusal codes before it reads any data,
  reads the subject's EHR through the caller's CDR port as the stored
  queries the module's deployment registered, evaluates the module with the
  terminology server answering through `ferrobridge-term`, and keeps the
  result as a sealed decision record. `get_result` returns a result only to
  a caller whose CDR reads the subject's EHR, and refuses an unknown `uid`
  and an unreadable one with the one code `R-RESULT-UNKNOWN`. A CDR that
  fails a query keeps a `failed` result with `cdr_failure`.
