- Each API client and each CDS client is held to the evaluations in flight
  the `limits` runtime setting allows it, read at each call so a lowered
  bound applies to the next evaluation. An evaluation over the bound, a
  `POST` under `/api/v1/evaluations`, answers `503` with `Retry-After: 1`
  and a problem. The AQL change poll of every replica together keeps under
  the `cdr` setting's `poll_in_flight`, now at most 64: each query takes one
  of the deployment's slots, and a round that finds them all held waits for
  the next.
