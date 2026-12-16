- `ferrotask keys publication-key --format openpgp|jws --signer <namespace>`
  makes a signer's publication key for `artefact sign`: an
  ML-DSA-65+Ed25519 OpenPGP key or an ML-DSA-65 JWS key, written to a new
  owner-only file, with its certificate or JSON Web Key in the form
  `[[keys.artefact_trust]]` reads.
