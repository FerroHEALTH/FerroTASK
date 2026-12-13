- A work plan definition is parsed once per content hash per process: the
  store and the routes read an execution's definition through one cache, and
  read its canonical bytes only the first time they meet its hash.
