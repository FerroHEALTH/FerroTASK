- A parallel repeat creates every instance when it is reached (PROC 2.0.0
  draft, `REPEAT_SPEC`). The instances come from `instances`, which is
  evaluated once as a count or a list, or from `max_count`. Each instance
  has its number as `iteration` and `execution_number`. A list element is
  bound to `instance_variable` as a `CONTEXT_VALUE` scoped to its
  instance. With `instance_is_focus` the element becomes the instance's
  focus, with its patient's EHR, or the instance fails with
  `focus_unresolved`. `join_count` completes the repeat once that many
  instances completed and closes the open ones. Activation through the
  store now creates the instances and resolves every focus through the
  CDR. The E14 conformance cases replace their pending line.
