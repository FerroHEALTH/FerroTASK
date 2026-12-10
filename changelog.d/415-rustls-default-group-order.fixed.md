- The terminology client and the object-lock sink fall back to X25519 again
  with a peer that lacks X25519MLKEM768. rustls 0.23.48 orders its default
  groups P-384 before X25519, so both clients had agreed on P-384. The binary
  now installs the `ferrohealth-server` provider as the rustls process
  default before it builds a client.
