- A task's priority is the plan's own expression: `TASK.priority`, else its
  task definition's, an expression of type `Terminology_code` that the
  engine evaluates when the task is created and again whenever a variable it
  reads changes. A value that reads a patient-derived variable applies
  without a person only under a grant on the work plan definition that names
  the task, with the A2b switch on, and the event names the grant as its
  `authorisation`; otherwise it is a `PROPOSAL` of kind `priority`. A
  priority set with `PATCH /task_execution/{uid}` is pinned, and a `null`
  priority clears the pin so the expression applies again.
