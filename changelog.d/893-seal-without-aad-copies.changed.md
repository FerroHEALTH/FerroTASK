- Sealing and opening a record build its additional data on the stack:
  a seal now makes 2 allocations instead of 4 and an open 1 instead of 3.
  The additional data's bytes are unchanged, so every stored record still
  opens.
