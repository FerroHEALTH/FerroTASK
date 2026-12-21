- The console is rebuilt as a Laravel for Rust app with Inertia and React,
  drawn with FerroUI's `@ferrohealth/ui` 0.25.0 on the family's approved
  design. A person signs in by SMART App Launch 2.2.0 as before and reaches
  the Overview: the executions that need attention, the active executions,
  the commit points waiting, the cards per decision module with their
  accepted share, the state of the commit, dispatch, timer, callback and
  journal lanes, and the oldest executions that need attention, each part
  read on its own under the person's token and drawn as its failure when
  the server refuses it. Preferences, Help, the sign-in pages and the
  not-found page are built; the definitions, executions, work plans,
  decision modules, operations, settings and audit pages follow on the same
  stack. Breaking: the console takes `APP_KEY` and `APP_URL`, listens where
  `SERVER_HOST` and `SERVER_PORT` say, and reads `[site]` in place of
  `[server]`; its image holds the page bundle under `/app` and probes
  `GET /up`, and `ferrotask-console` with no argument serves.
