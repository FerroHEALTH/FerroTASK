-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- The erasure queue, the reconciliation's candidates and the CDR erase
-- events parked during a sink outage (docs/architecture.md sections 8.1 and
-- 8.5). Each names the EHR's random subject_key id and carries no value
-- derived from the EHR id, so it resolves to nothing once the key is
-- destroyed, and a control-plane row names the journal entry that records
-- it. No specification governs this: our own design.

-- Pending erasures, each queued by an explicit signal and drained by the
-- privacy role.
CREATE TABLE erasure_request (
  request_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  key_id uuid NOT NULL,
  origin text NOT NULL CHECK (
    origin IN ('privacy_request', 'confirmed_candidate', 'cdr_erase_event')
  ),
  requested_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  journal_entry bytea NOT NULL CHECK (octet_length(journal_entry) = 32)
);
CREATE INDEX erasure_request_by_key ON erasure_request (key_id);

-- EHRs the privacy role's daily reconciliation found deleted or unknown on
-- the CDR's existence check. A 404 never raises one. The privacy role
-- decides each candidate once, a confirm citing a CDR reference and a
-- dismissal giving its reason, and the decision names its journal entry.
CREATE TABLE erasure_candidate (
  candidate_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  key_id uuid NOT NULL,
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
    CHECK ((decision IS NULL) = (decision_journal_entry IS NULL))
);
CREATE INDEX erasure_candidate_by_key ON erasure_candidate (key_id, candidate_id);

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

-- CDR erase events the application role's feed reader read while the sink
-- could not be written; not a control-plane table.
CREATE TABLE erase_event_pending (
  feed_domain text NOT NULL CHECK (feed_domain <> ''),
  feed_seq bigint NOT NULL CHECK (feed_seq >= 0),
  key_id uuid NOT NULL,
  received_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  PRIMARY KEY (feed_domain, feed_seq)
);

-- The decision records of the subject being erased: those sealed under the
-- key the erasure destroys. The erasure clears every context value's
-- reference to one, a group-subject execution's included, so no reference
-- to an erased subject's record survives and none holds it from the purge.
CREATE FUNCTION erasing_results() RETURNS SETOF uuid
LANGUAGE sql STABLE
BEGIN ATOMIC
  SELECT instance_id FROM history
  WHERE event_kind = 'decision_record'
    AND key_id = nullif(current_setting('ferrotask.erasing_key', true), '')::uuid;
END;

CREATE POLICY context_value_erased_result ON context_value FOR UPDATE TO ferrotask_privacy
  USING (names_uid IN (SELECT erasing_results()))
  WITH CHECK (names_uid IS NULL);
