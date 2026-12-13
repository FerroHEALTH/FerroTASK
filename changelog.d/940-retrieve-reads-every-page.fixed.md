- The retrieve reads every row of a data requirement's query. The query is
  ordered by the composition's version uid and read in pages of 1,000 rows
  until a short page, so a CDR that serves at most a page of an unbounded
  query, 10,000 rows on the reference CDR, no longer cuts a subject's
  history short. The re-read of a watched requirement pages the same way.
