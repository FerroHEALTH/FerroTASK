- The post-quantum inventory: `docs/post-quantum.md` and
  `conformance/post-quantum.tsv` list every cryptographic use with its
  algorithm, whether it resists a quantum attacker, the standard of its
  post-quantum form and the test behind each safe row, and the README
  carries its badge, held by CI. The testkit's PostgreSQL and
  `compose.yaml` offer the hybrid key exchange X25519MLKEM768 first
  (`ssl_groups`), a test shows the store connection agreeing on it, and
  `deny.toml` bans OpenSSL and `native-tls`.
