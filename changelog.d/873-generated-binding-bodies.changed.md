- `POST /task_execution/{uid}/transition` reads the generated
  `UPDATE_TASK_TRANSITION`: its `composition` is a canonical `COMPOSITION`,
  with `_type`, or a FLAT document of the template `openehr-template-id`
  names, either checked against the task's template before the commit.
  `POST .../allocation` reads the generated `UPDATE_ALLOCATION`: an
  assignment states the new owner's roles in `owner_roles`, which replaces
  `roles`, is matched against the task's `PERFORMER_SPEC` and is recorded
  in the `ALLOCATION_EVENT`.
