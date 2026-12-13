- `[credentials.privacy_cdr]` and `[credentials.service_cdr]` are now two
  FerroHEALTH family tables each: `oauth`, `ferrohealth-smart`'s client
  credentials table (`issuer` or `token_endpoint`, `client_id`,
  `client_auth = "private_key_jwt"`, `private_key_file`, `kid`), and `tls`,
  the family's outbound TLS table (`trust_roots_file`,
  `client_identity_file` with the certificate chain and key in one PEM).
  `assertion_key_file`, `assertion_key_id`, `cdr_trust_roots_file`,
  `client_certificate_file` and `client_key_file` are removed. FerroTASK
  still refuses a classical assertion key, a client secret, a scope, a
  hand-set `certificate_bound` and a TLS minimum below 1.3.
