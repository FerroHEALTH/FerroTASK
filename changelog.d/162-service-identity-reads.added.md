- Background reads take the CDR adapter of the service identity alone
  (`ServiceCdr`, built only from its client credentials token), so the
  change feed, the AQL poll and later background evaluations can never
  read under a person's exchanged token. The deployment guide states that
  the CDR must bind a system caller by every EHDS Art 8 restriction.
