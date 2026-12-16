- `ferrotask artefact sign` signs a `release_candidate` work plan, task
  definition or decision module as its `published` version, with an
  ML-DSA-65+Ed25519 OpenPGP key or an ML-DSA JWS key. It refuses another
  state, a digest other than the console's, an approver the description
  names as author and a module with no or a failing test case, and writes
  the identifier without its modifier, the digest, the signature and the
  approval. `[[keys.artefact_trust]]` and `artefact check --trust` also
  read an ML-DSA-65+Ed25519 OpenPGP certificate.
