- The `terminology.server.fhir_version` runtime setting is gone. It admitted
  only `R4`, the release FerroTASK always speaks to the terminology server,
  so a settings document now names the server by `url` alone and a
  document that still carries `fhir_version` is refused as an unknown
  member.
