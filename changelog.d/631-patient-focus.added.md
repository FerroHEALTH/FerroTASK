- An item execution is created with its focus (PROC 2.0.0 draft, "Group
  subjects", item "Patient focus"). The engine evaluates a task's `focus`
  over the plan context, and asks the CDR for the EHR of a `PARTY_REF` to
  a person, which becomes the execution's `ehr_id`. The execution's
  `ITEM_EXECUTION_CREATED_EVENT` carries both. A person whose EHR the CDR
  does not resolve fails the new execution with the coded reason
  `focus_unresolved`. Plan conditions read a context variable by its
  bare name, as the draft's expressions do. The E10 conformance cases now
  resolve their patients this way.
