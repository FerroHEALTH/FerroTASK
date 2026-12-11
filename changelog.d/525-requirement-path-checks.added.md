- A data requirement's element and anchor paths are checked at load against
  the deployment's operational templates: a path that names no node, can match
  more than one node within a row or ends at a type its `rm_type` does not
  admit is refused, an anchor path must end at a `DV_DATE_TIME` or `DV_DATE`,
  and an `OBSERVATION` requirement whose paths name more than one events node
  is refused, while one that names one gives a row per event.
