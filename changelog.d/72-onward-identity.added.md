- A person's CDR calls carry that person's identity: `[credentials.onward]`
  configures the token exchange (RFC 8693) at the CDR's authorization
  server, which FerroTASK reaches as its service identity's client by
  `private_key_jwt` and asks for the `cdr` runtime setting's `scope_ceiling`
  read at each exchange. A token of another issuer, an unset ceiling and a
  refused exchange are typed refusals with the upstream status, and nothing
  falls back to the service identity. An engine commit's audit description
  names the decision record and the artefact hash, and for A2b the grant and
  its approver.
