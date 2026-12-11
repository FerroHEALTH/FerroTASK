- Background reads go through `ServiceCdr`, the CDR adapter built only from
  the service identity's client credentials token: the change lane `serve`
  runs reads the feed and polls through it, so no background read can carry
  a person's exchanged token. The deployment guide states that the CDR must
  bind a system caller by every EHDS Art 8 restriction.
