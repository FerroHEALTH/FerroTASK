- A worklist task of an EHR the caller's own token does not read in the CDR
  is never shown (EHDS Art 8). The CDR is asked once per distinct EHR on the
  page per request, and each answer is kept in memory for 60 seconds per
  token subject and EHR. A page short of readable tasks is refilled from the
  next slice, at most 5, then answers short; the `openehr-continuation`
  header names where the next page continues. The `count=true` total is an
  upper bound that no CDR restriction lowers.
