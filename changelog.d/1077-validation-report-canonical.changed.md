- The dry run of `POST /definition?dry_run=true` answers the drafts'
  `VALIDATION_REPORT` in its canonical JSON: it carries `"_type":
  "VALIDATION_REPORT"`, and a definition or module that would load answers
  no `refusals`, `pointers` or `messages` list. A client that read the three
  empty lists reads an absent list as empty.
