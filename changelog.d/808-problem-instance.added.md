- Every refusal of the REST API and the CDS Service names the server's
  request id as its problem's `instance`, a `urn:uuid:` URI, as the stack's
  own refusals do, through `ferrohealth-server` 0.16.6. The per-client
  evaluation bound counts its evaluations through that crate's
  `caller_concurrency`, with the bounds still read from the `limits`
  setting at each call.
