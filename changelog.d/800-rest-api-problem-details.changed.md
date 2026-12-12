- Every refusal of the REST API, the SMART guard, the evaluation limits,
  the token exchange and the callback endpoint is RFC 9457 problem details
  (`application/problem+json`), as FerroEHR answers. The `type` is one of
  FerroTASK's problem types under `https://ferrotask.eu/problems/`, chosen
  by the status; the extension member `codes` names each `openehr_proc` or
  `openehr_cds` code, `violations` each rule and JSON pointer, and a CDR
  failure adds `upstream_status`, `refusal_class` and `cdr_request_id`.
