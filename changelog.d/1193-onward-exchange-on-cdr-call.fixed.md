- The REST API exchanges a person's token for the CDR when a request first
  reaches the CDR, at most once per request, so the settings and other routes
  that never reach the CDR answer at first start, before the `cdr` setting
  names a scope ceiling. A route that reaches the CDR with no ceiling still
  answers `502` with `P-CDR`.
