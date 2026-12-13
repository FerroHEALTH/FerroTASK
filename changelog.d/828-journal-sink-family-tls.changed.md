- The object-lock journal sink reaches its object store through the
  family's outbound TLS table, `[journal.sink.tls]` (`trust_roots_file`,
  `trust_roots_without_revocation_file`, `client_identity_file`), built by
  `ferrohealth-smart`'s `ServerTls` over the family provider: TLS 1.3 with
  X25519MLKEM768 first, the platform's roots beside the table's, and the
  endpoint's chain checked for revocation before the first publish.
  `[journal.sink] ca_file` is removed, and a TLS minimum below 1.3 is
  refused.
