- A parallel repeat reached with fewer instances than its `join_count`
  (none included) creates no instance (PROC 2.0.0 draft, `REPEAT_SPEC`).
  Its own execution, with no `iteration`, moves from `planned` to `failed`
  at once with the coded reason `join_unreachable`, whose text states the
  count. The draft's repeat section and transition table state this, and
  two E14 conformance cases cover no instance and one instance for a
  `join_count` of 2.
