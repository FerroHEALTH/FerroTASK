- An evaluation makes about a fifth fewer allocations: a request with no
  FLAT composition is read once straight to its typed form, the entries of
  a retrieved composition are moved out of its JSON instead of copied, a
  quantity or a reference is read from its JSON without a copy, and the
  duration steps of a difference are built without writing and reading
  text. `ferrotask-bench evaluation` reports the allocations, bytes and time
  of one evaluation of each example module.
