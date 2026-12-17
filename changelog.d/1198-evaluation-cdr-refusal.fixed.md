- The evaluation service's routes answer a CDR failure of their access
  check with `502` and `B-CDR` carrying the CDR's `upstream_status`,
  `refusal_class` and `cdr_request_id` where it gave them, as every other
  route does.
