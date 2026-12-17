- The quickstart `compose.yaml` serves the REST API. The server takes its
  service identity and token exchange at FerroSMART, a key-encryption key,
  a lookup key and an access record lane to Blaze, its audit record
  repository, each from a secret file the header makes. The `console`
  profile is renamed `family`: FerroSMART 0.13.0 serves over TLS from the
  development CA as the authorization server of the console, the server
  and FerroEHR, which now takes FerroSMART's tokens alone. Make the new
  secrets, apply the server's client document and grant its service
  identity at FerroEHR as the header says.
