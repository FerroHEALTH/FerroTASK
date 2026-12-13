<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# The corpus bases

The modules here are the bases the CDS corpus cases edit, and the fixtures FerroTASK's tests read. They are FerroTASK's own example content, synthetic and not for clinical use, written to the CDS 3.0.0 draft as FerroTASK's reader reads it.

## The worked sepsis screen module

The module counts three bedside criteria of a suspected sepsis, after the
quick Sequential Organ Failure Assessment of Seymour et al. (JAMA
2016;315(8):762-774), which its evidence reference cites: a respiratory rate
of 22 per minute or more, a systolic blood pressure of 100 mm Hg or less,
and altered mentation. Two criteria make sepsis likely. FerroHEALTH wrote
the module, its template and its archetypes; no guideline text and no
licensed terminology content is copied, and the module uses no SNOMED CT
or LOINC code. Its archetype and template identifiers are examples, not
CKM artefacts.

The module is `published`, so it loads only with a signature that verifies
under a key the deployment trusts (CDS draft, Digests and signatures). It is
signed once with an ML-DSA-65 key generated for it: a detached, unencoded
JWS (RFC 7515, RFC 7797) under the `kid` `example-content-2026-12` for the
signer `org.example`. Only the public key and the signature are committed;
the private key was discarded when the signature was made, so the module
cannot be re-signed and a change to it needs a new example key. Check the
pair offline with:

```sh
ferrotask artefact check --settings <settings.json> \
  --template conformance/cds-cases/bases/sepsis_screen.opt \
  --trust org.example=conformance/cds-cases/bases/sepsis_screen.public.jwk.json \
  conformance/cds-cases/bases/sepsis_screen.module.json \
  conformance/tp-cases/bases/sepsis_screening.work_plan.json
```

The example key is draft example material and no test key: the testing
rule that every key a test uses is generated when the case runs
(`.claude/rules/testing.md`) still holds, and a test signs with a key it
generates; it reads this public key only to verify the committed example.
