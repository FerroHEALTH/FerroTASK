- A person's CDR call while the replica cannot serve its runtime settings
  answers `503` `P-UNAVAILABLE` ("the runtime settings cannot be served"),
  and a CDS Hooks call `503` with `Retry-After`; with the settings served
  and no scope ceiling it answers `502` `P-CDR` as before.
