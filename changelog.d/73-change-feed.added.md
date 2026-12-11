- Change detection through the reference CDR's change feed, an extension of
  that CDR: with `[credentials.service_cdr]` and the `cdr` runtime setting's
  `change_feed_reader`, `serve` reads both feed domains after FerroTASK's own
  position, applies each page with the position in one store transaction,
  acknowledges it, and turns an `erase` event into a journalled erasure
  request, held as a pending row during a sink outage. `config check` states
  what the CDR needs.
