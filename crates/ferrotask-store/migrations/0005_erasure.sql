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

-- The keys an erasure destroys: the subject's own, and each focus's party
-- key linked to it, which names the same patient (section 8.5).
CREATE FUNCTION erasing_keys() RETURNS SETOF uuid
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp
BEGIN ATOMIC
  SELECT nullif(current_setting('ferrotask.erasing_key', true), '')::uuid
  UNION
  SELECT party_key_id FROM subject_key_link
  WHERE ehr_key_id = nullif(current_setting('ferrotask.erasing_key', true), '')::uuid;
END;

-- Locks the rows of the keys an erasure destroys until its transaction
-- ends, and returns whether the subject's own is still there. It waits for
-- every transaction that has written a row under one of them (section 8.5,
-- "Writers and the erasure"). The group executions the subject is a member of
-- are locked first, since a writer locks an execution before a key. The privacy role may delete a key and change
-- none, so the lock is taken here.
CREATE FUNCTION hold_erasing_keys() RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $hold$
BEGIN
  PERFORM FROM work_plan_execution
  WHERE execution_id IN (SELECT execution_id FROM erasing_members())
  ORDER BY execution_id FOR NO KEY UPDATE;
  PERFORM FROM subject_key
  WHERE key_id = nullif(current_setting('ferrotask.erasing_key', true), '')::uuid
  FOR UPDATE;
  IF NOT FOUND THEN
    RETURN false;
  END IF;
  PERFORM FROM subject_key WHERE key_id IN (SELECT erasing_keys()) ORDER BY key_id FOR UPDATE;
  RETURN true;
END
$hold$;

-- The members of group executions sealed under the key of the subject
-- being erased: each patient's own items in a group with no key of its own
-- (section 8.5). Only the columns a tombstone keeps, none personal.
CREATE FUNCTION erasing_members() RETURNS TABLE (
  item_execution_id uuid, execution_id uuid, plan_execution_id uuid, is_group boolean,
  item_id text, execution_number integer, parent uuid, retry_of uuid, state text
)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp
BEGIN ATOMIC
  SELECT i.item_execution_id, i.execution_id, i.plan_execution_id, i.is_group, i.item_id,
    i.execution_number, i.parent, i.retry_of, i.state
  FROM item_execution i JOIN work_plan_execution w ON w.execution_id = i.execution_id
  WHERE w.key_id IS NULL AND i.key_id IN (SELECT erasing_keys())
  ORDER BY i.execution_id, i.item_execution_id;
END;

-- Replaces the erased patient's group member `member` with its tombstone,
-- in the clear, in the state `to_state`; when `left_at` is given, leaves the
-- member's scope and every scope inside it at that history sequence and
-- disarms their timers, subscriptions and watches.
CREATE FUNCTION tombstone_member(member uuid, tombstone json, to_state text, left_at bigint)
RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
DECLARE
  inside uuid[];
BEGIN
  UPDATE item_execution SET record = tombstone, record_sealed = NULL, key_id = NULL,
    seal_algorithm = NULL, state = to_state, row_version = row_version + 1
  WHERE item_execution_id = member AND key_id IN (SELECT erasing_keys());
  IF NOT FOUND THEN
    RAISE EXCEPTION 'member % is not sealed under the subject being erased', member;
  END IF;
  IF left_at IS NULL THEN
    RETURN;
  END IF;
  WITH RECURSIVE live AS (
    SELECT scope_id FROM scope WHERE record_uid = member AND left_at_seq IS NULL
    UNION
    SELECT s.scope_id FROM scope s JOIN live ON s.enclosing_scope = live.scope_id
    WHERE s.left_at_seq IS NULL
  )
  SELECT array_agg(scope_id) INTO inside FROM live;
  IF inside IS NULL THEN
    RETURN;
  END IF;
  UPDATE timer SET disarmed_at = clock_timestamp()
  WHERE scope_id = ANY(inside) AND fired_at IS NULL AND claimed_at IS NULL AND disarmed_at IS NULL;
  UPDATE subscription SET disarmed_at = clock_timestamp()
  WHERE scope_id = ANY(inside) AND disarmed_at IS NULL;
  UPDATE watch SET disarmed_at = clock_timestamp()
  WHERE scope_id = ANY(inside) AND disarmed_at IS NULL;
  UPDATE scope SET left_at_seq = left_at, row_version = row_version + 1
  WHERE scope_id = ANY(inside);
END
$$;

-- Each group member an erasure ended, until `serve`'s scheduler has run
-- the engine's step after the move for it, so its group's aggregate state
-- follows (section 8.5).
CREATE TABLE erased_member (
  item_execution_id uuid PRIMARY KEY,
  execution_id uuid NOT NULL,
  erased_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
