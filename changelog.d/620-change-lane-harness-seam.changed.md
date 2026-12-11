- `ferrotask-server` gains the `harness` feature, which alone compiles
  `ChangeLane::with_cdr`, the seam that runs the change lane over a CDR
  client a harness built. The release build leaves it off, so every
  production change lane reads through the service identity's `ServiceCdr`.
