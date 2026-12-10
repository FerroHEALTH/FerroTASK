- The execution store runs on PostgreSQL 18 as well as 19, and refuses a
  server older than 18 at `ferrotask migrate` and at connect with an error
  that names the release it found. PostgreSQL 19 stays the default of the
  quickstart and the test suite; CI runs the container suites on both.
