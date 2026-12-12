- The `systems` runtime setting is an object of `services` and
  `organisations`. A service names the OAuth 2.0 `client_id` its callbacks
  come from and every operation FerroTASK may call on it, each with its
  `endpoint`, its signature and exactly one action class of section 10.1
  (`worklist_priority` excepted); an organisation an `EXTERNAL_REQUEST_TASK`
  posts to is keyed by its `PARTY_REF` namespace and id, with its `endpoint`
  and `client_id`. The settings validation refuses an operation with no class
  or another class, a URL that is not `https`, and a `client_id` two senders
  share. The old list of systems with one endpoint each is refused.
