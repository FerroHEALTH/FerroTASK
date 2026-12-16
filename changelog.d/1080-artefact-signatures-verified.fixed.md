- A `published` work plan or task definition loads only when one of its
  signatures verifies over its canonical form under a key the deployment
  trusts for the signer's namespace, as a decision module does. Each
  signature of one that does not is refused with the code of the first
  check it fails: `L-SIGNATURE-SIGNER` for a signer and key the deployment
  does not trust, `L-SIGNATURE-FORM` for a value that is no signature of its
  format, and `L-SIGNATURE` for a signature made over another digest, in the
  load, the dry run and `ferrotask artefact check` alike. A decision module's
  signatures are refused with the same three codes.
- The trusted signing keys are one section for decision modules and Task
  Planning definitions, `[[keys.artefact_trust]]`. A bootstrap file that
  still names `[[keys.module_trust]]` is refused at start; rename the
  section.
