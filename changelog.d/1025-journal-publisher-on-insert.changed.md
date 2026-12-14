- The journal publisher runs on each outbox entry any replica or job
  writes, by a database notification, where it ran every 2 seconds; a
  failed pass is tried again after the `journal` setting's
  `publish_interval`, and a pass runs once a minute at rest. A server at
  rest runs fewer PostgreSQL transactions (#1025).
