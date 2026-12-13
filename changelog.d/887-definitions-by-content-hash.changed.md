- Task Planning definitions a work plan refines are parsed once per content
  per process, as work plans are, and both are found by the artefact's
  content hash, so a state read fetches a definition's canonical bytes only
  the first time: a task transition at 64 tasks allocates 803 KB instead of
  945 KB. The store now refuses an artefact whose content hash is not the
  SHA-256 of its canonical bytes (`artefact_content_hash`).
