- FerroTASK takes `ferrohealth-server` 0.16.5, whose `run::Run` installs the
  family TLS provider as the rustls process default, with
  `ferrohealth-telemetry` 0.6.4 and `ferrohealth-usage-report` 0.9.1. The
  binary's own install of that provider is gone, and its clients still fall
  back to X25519 with a peer that lacks X25519MLKEM768.
