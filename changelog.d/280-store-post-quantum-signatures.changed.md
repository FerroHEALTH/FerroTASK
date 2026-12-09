- The execution store holds its anchors, head checkpoints, restore epochs
  and journal entries as OpenPGP v6 signature packets by the composite
  ML-DSA-65+Ed25519 (RFC 9980 algorithm ID 30) with the signing key's v6
  fingerprint, in place of 64-byte Ed25519 signatures, and every chain
  hash, Merkle root, HMAC index, sealed value and wrapped key names its
  algorithm. A row naming an algorithm the store does not admit is
  refused.
