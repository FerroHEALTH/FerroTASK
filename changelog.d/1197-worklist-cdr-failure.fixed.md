- `GET /worklist` and `POST /worklist` answer a CDR failure while a page
  rechecks a proposal or probes which EHRs the caller reads with `502` and
  `P-CDR`, carrying the CDR's `upstream_status`, `refusal_class` and
  `cdr_request_id` where it gave them. A store failure still answers `503`
  with `P-UNAVAILABLE`.
