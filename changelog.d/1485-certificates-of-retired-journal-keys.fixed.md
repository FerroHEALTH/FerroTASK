- `[keys] journal_certificates_file` holds the certificates of retired journal
  keys beside the one in use, so the entries a former key signed still verify
  after a key change. Before, the file took one certificate per role, and a
  restore refused every entry under the former key, erasure requests included.
