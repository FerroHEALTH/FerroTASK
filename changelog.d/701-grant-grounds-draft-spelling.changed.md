- An A2b grant's GDPR grounds take the CDS 3.0.0 draft's `ART22_GROUND` and
  `ART9_GROUND` from `openehr-cds`, and the `automation_grant` table stores
  them in the draft's spelling: `contract`, `law` or `explicit_consent` for
  Art 22(2), and `explicit_consent` or `substantial_public_interest` for
  Art 9(2). Breaking: `automation::approval` no longer defines `Art22Ground`
  or `Art9Ground`, a caller imports them from
  `openehr_cds::draft::cds_3_0::module`, and a grant with a ground outside
  either enumeration is refused. A pre-v0.1.0 database is recreated.
