- Activating an execution and moving its tasks no longer copy the work plan
  or the execution's records to walk or scan them, and a write in a
  transaction no longer copies the records it leaves alone: activating 64
  parallel tasks makes 42,708 allocations instead of 148,018, and a task
  transition in such an execution about 1,900 instead of 4,900.
