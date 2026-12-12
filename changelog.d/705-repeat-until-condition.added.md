- A sequential repeat now stops by its `until_condition` and by an
  `until` that is an `ITEM_EVENT`. Before each further iteration the store
  evaluates the condition over the stored context values: `True` ends the
  repeat, `False` or a result driven by data that is not recorded lets the
  next iteration start, and an unknown result creates no further iteration.
  An `ITEM_EVENT` until that occurs while the repeat is open is recorded in
  the scope of its open iteration, and no iteration starts after that one
  ends.
