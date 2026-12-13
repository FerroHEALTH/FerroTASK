- An external request is dispatched inside its performer's request. A
  performer's `commence` of a blocking `EXTERNAL_REQUEST_TASK`, or `complete`
  of a non-blocking one, posts its `DISPATCH_REQUEST` to the recipient
  organisation's endpoint under that organisation's `[[credentials.systems]]`
  client and records the move as the performer's. An organisation the
  `systems` setting no longer configures holds the task with `P-STATE`, and a
  post that fails fails the task and answers `P-UNAVAILABLE` with the
  upstream status.
- A system request's completing callback may carry `outputs`, its outputs by
  name, which the call's `output_map` binds to its context variables; an
  output the operation does not declare, or one its variable cannot hold, is
  refused with `P-PARAMETER`.
