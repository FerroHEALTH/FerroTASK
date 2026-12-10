-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- The erasure queue and the reconciliation's candidates
-- (docs/architecture.md section 8.5). Each names the lookup key its HMAC
-- index was made under with the index's algorithm (section 26), and the
-- journal entry that records it. No specification governs this: our own
-- design.

-- Pending erasures, each queued by an explicit signal and drained by the
-- privacy role.
CREATE TABLE erasure_request (
  request_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  ehr_index bytea NOT NULL CHECK (octet_length(ehr_index) = 32),
  origin text NOT NULL CHECK (
    origin IN ('privacy_request', 'confirmed_candidate', 'cdr_erase_event')
  ),
  requested_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  journal_entry bytea NOT NULL CHECK (octet_length(journal_entry) = 32),
  lookup_key_id text NOT NULL CHECK (lookup_key_id <> ''),
  ehr_index_algorithm text NOT NULL,
  CONSTRAINT erasure_request_ehr_index_algorithm CHECK (ehr_index_algorithm IN ('hmac-sha-256'))
);

-- EHRs the privacy role's daily reconciliation found deleted or unknown on
-- the CDR's existence check. A 404 never raises one. The privacy role
-- decides each candidate once, a confirm citing a CDR reference and a
-- dismissal giving its reason, and the decision names its journal entry.
CREATE TABLE erasure_candidate (
  candidate_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  ehr_index bytea NOT NULL CHECK (octet_length(ehr_index) = 32),
  existence text NOT NULL CHECK (existence IN ('deleted', 'unknown')),
  cdr_deleted_at timestamptz,
  cdr_audit_reference text CHECK (cdr_audit_reference <> ''),
  CONSTRAINT erasure_candidate_deletion_only_when_deleted CHECK (
    existence = 'deleted' OR (cdr_deleted_at IS NULL AND cdr_audit_reference IS NULL)
  ),
  raised_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  decision text CHECK (decision IN ('confirmed', 'dismissed')),
  decided_by text CHECK (decided_by <> ''),
  decided_at timestamptz,
  reason text CHECK (reason <> ''),
  confirm_reference text CHECK (confirm_reference <> ''),
  CONSTRAINT erasure_candidate_decision_whole CHECK (
    (decision IS NULL) = (decided_by IS NULL) AND (decision IS NULL) = (decided_at IS NULL)
  ),
  CONSTRAINT erasure_candidate_dismissal_reason CHECK (decision IS DISTINCT FROM 'dismissed' OR reason IS NOT NULL),
  CONSTRAINT erasure_candidate_confirm_reference CHECK (
    (decision IS NOT DISTINCT FROM 'confirmed') = (confirm_reference IS NOT NULL)
  ),
  decision_journal_entry bytea CHECK (octet_length(decision_journal_entry) = 32),
  CONSTRAINT erasure_candidate_decision_journalled
    CHECK ((decision IS NULL) = (decision_journal_entry IS NULL)),
  lookup_key_id text NOT NULL CHECK (lookup_key_id <> ''),
  ehr_index_algorithm text NOT NULL,
  CONSTRAINT erasure_candidate_ehr_index_algorithm CHECK (ehr_index_algorithm IN ('hmac-sha-256'))
);
CREATE INDEX erasure_candidate_by_index ON erasure_candidate (ehr_index, candidate_id);

CREATE FUNCTION refuse_redecision() RETURNS trigger
LANGUAGE plpgsql AS $refuse$
BEGIN
  IF OLD.decision IS NOT NULL THEN
    RAISE EXCEPTION 'the candidate is already decided'
      USING ERRCODE = 'check_violation', CONSTRAINT = 'erasure_candidate_decided_once';
  END IF;
  RETURN NEW;
END
$refuse$;

CREATE TRIGGER erasure_candidate_decided_once BEFORE UPDATE ON erasure_candidate
  FOR EACH ROW EXECUTE FUNCTION refuse_redecision();
