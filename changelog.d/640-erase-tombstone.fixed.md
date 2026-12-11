- The change feed reader reads the reference CDR's erasure tombstone of a
  deleted EHR, whose entry names no `vo_id`, so the feed `erase` event
  queues its erasure; before, the reader refused the whole page.
