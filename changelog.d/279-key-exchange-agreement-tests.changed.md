- Tests show the listener, the terminology client and the OTLP export
  agreeing on X25519MLKEM768 with a side that offers it and on X25519 with a
  classical-only one, against the family's test peer from
  `ferrohealth-server` 0.16.4, and the post-quantum inventory names each
  test. FerroTASK takes `ferrohealth-server` 0.16.4 and
  `ferrohealth-config` 0.5.3, which change nothing it does.
