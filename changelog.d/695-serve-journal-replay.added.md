- After a restore, `serve` replays the journal window of the lost window
  from the sink once the restore epoch is written. Each entry is verified
  against its role's journal certificate, and each artefact upload against
  the templates the CDR serves, so safe mode can be lifted. The three
  roles' certificates are one file named by the new bootstrap key `[keys]
  journal_certificates_file`, which `serve` needs. The start is refused
  when the file does not read, a certificate does not parse or names no
  one role, or a role is missing or named twice. `ferrotask keys
  journal-key` now takes `--role application|privacy|signer`, which its
  user ID names, and `ferrotask keys journal-certificates` writes the
  certificates of the keys on standard input.
