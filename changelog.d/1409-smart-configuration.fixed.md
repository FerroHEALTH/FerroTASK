- FerroTASK serves `/.well-known/smart-configuration` below `[auth] public_url`
  (#1409). The console reads it on an EHR launch, which could not succeed
  without it. The document names the endpoints of the authorization server
  `[auth]` trusts and FerroTASK's scope capabilities. With several
  `[auth.issuer.<name>]` tables, FerroTASK now needs `[auth] described_issuer`
  to name the one the document describes, and refuses to start without it.
