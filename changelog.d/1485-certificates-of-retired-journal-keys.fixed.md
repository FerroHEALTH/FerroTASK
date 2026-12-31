- `[keys] journal_certificates_file` holds the certificates of retired journal
  keys beside the one in use, so the entries a former key signed still verify
  after a key change. Before, the file took one certificate per role, and a
  restore refused every entry under the former key, erasure requests included.
- The replay after a restore stops at an entry whose key has no certificate in
  that file, and applies it and the entries after it in their order once the
  certificate is there or a person accepted the entry by name. Until then the lift
  and the restore report name the entry, its key, and how many patients whose
  erasure comes from that entry on can still be read. Before, it refused the
  entry and went on, so a halt under a former key was lost.
