- A clinical approver grants a work plan definition's patient-derived task
  priorities through its approval rows: a `POST` of an `AUTOMATION_GRANT`
  to `/definition/{id}/approval` naming `tasks` in place of `outputs`
  covers the action `priority` on each task whose priority reads a
  patient-derived variable. With the `[automation] unattended_clinical`
  switch on, such a priority then applies with the grant recorded as its
  event's `authorisation`, where it was a proposal before. A task whose
  priority is a constant, a workflow fact or a library expression is
  refused with `P-POLICY`, and a grant on a plan that names outputs with
  `P-REQUEST`. A grant row now shows its `tasks`.
