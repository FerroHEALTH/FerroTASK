- `POST /callback_notification` takes a `CALLBACK_NOTIFICATION` from a configured
  system or organisation, authenticated by its OAuth 2.0 client, matches it to
  its task execution by `correlation_id` alone (PROC 2.0.0 draft, rule E11)
  and accepts it only from the system or organisation the dispatch went to;
  any other callback gets the same `404` and is recorded nowhere. A callback
  moves the task as the draft's table gives, joins its entries to
  `reported_entries`, and with `completed` may carry a system task's output,
  which becomes the task's commit point in the same transaction. Each
  dispatch is recorded with its correlation id and its target, and closes
  when its task ends by any move.
