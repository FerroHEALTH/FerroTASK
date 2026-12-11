- The service identity and the privacy role's CDR identity authenticate by
  `private_key_jwt` with an ML-DSA-65 key only: a classical key stops
  `config check` and the start, and no client secret is taken. With
  `client_certificate_file` and `client_key_file` the identity presents its
  certificate over mutual TLS to the token endpoint and the CDR and takes
  only certificate-bound tokens (RFC 8705). A CDR `401` with
  `insufficient_user_authentication` (RFC 9470) is the typed refusal
  `cdr_assurance_refused`: the change lane applies nothing, waits with a
  bounded backoff, and the health document's `cdr_assurance` indicator
  names the status and the request id.
