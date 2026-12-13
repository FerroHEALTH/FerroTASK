- Task Planning definitions a work plan refines are parsed once per content
  per process, as work plans are, and both are found by a stored SHA-256 of
  their canonical bytes (the new `artefact.canonical_digest` column), so a
  state read fetches a definition's bytes only the first time: a task
  transition at 64 tasks allocates 803 KB instead of 945 KB.
