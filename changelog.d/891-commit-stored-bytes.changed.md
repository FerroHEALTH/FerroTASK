- The commit lane sends each composition to the CDR as the canonical JSON
  its commit point stores, with no decode, clone or re-encode, on the
  `openehr-*` crates 0.19.0, whose `contribution_create` takes pre-encoded
  version data. An attempt on a 1.4 KB composition makes 25 allocations
  instead of 83.
