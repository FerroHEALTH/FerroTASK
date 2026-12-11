- The engine dispatches PROC 2.0.0 draft hand-offs, external requests and
  system requests once through the deployment's dispatch channel, each with a
  new correlation id and its `DISPATCH_EVENT`: a blocking task is commenced and
  waits for its callback, a non-blocking one completes on dispatch, and a
  dispatch that cannot be made fails the task. A hand-off passes the work to its
  target plan, or starts its target definition as a work plan execution part of
  the task's execution. A `CALLBACK_NOTIFICATION` is matched to its open
  dispatch by correlation id alone and moves the task by the transition table,
  and a callback timeout or the end of the wait ends the task at once and sends
  its target a cancellation.
