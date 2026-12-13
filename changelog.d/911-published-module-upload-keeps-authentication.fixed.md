- A published decision module uploaded through `POST` on the CDS definitions
  route keeps its `authentication`: the store holds it beside the canonical
  form, the content hash stays the SHA-256 of the canonical form, and the
  hooks catalog, the next upload and the module's read verify and return the
  module with its signature, so the catalog serves the module's hooks under
  its trusted key.
