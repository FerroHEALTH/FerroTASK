- The README badges: the version of each standard FerroTASK implements, the
  SonarQube Cloud quality gate and coverage, the open errata, the
  specification patches, and the EHDS and CRA design records.
  `scripts/checks/conformance.sh` draws them from the pins, the patches and
  the pass lists, adds the corpus, perf and release badges once each has a
  source, and CI fails a badge that disagrees with its source.
