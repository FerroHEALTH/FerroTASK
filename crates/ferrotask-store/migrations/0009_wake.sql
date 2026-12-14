-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- The scheduler's wake-up (docs/architecture.md section 25.4): a row
-- change that gives the scheduler something new to do notifies the channel
-- ferrotask_due, once per transaction, so a replica at rest sleeps until
-- its next due instant and runs no transaction while nothing is due. No
-- specification governs this: our own design.

CREATE FUNCTION notify_due() RETURNS trigger
LANGUAGE plpgsql AS $notify$
BEGIN
  PERFORM pg_notify('ferrotask_due', '');
  RETURN NULL;
END
$notify$;

-- A timer armed, retimed or released by its claim; the scheduler's own
-- claim and firing notify nothing.
CREATE TRIGGER timer_armed_notifies_due AFTER INSERT ON timer
  FOR EACH ROW EXECUTE FUNCTION notify_due();
CREATE TRIGGER timer_moved_notifies_due AFTER UPDATE ON timer
  FOR EACH ROW WHEN (NEW.fired_at IS NULL AND NEW.claimed_at IS NULL AND NEW.disarmed_at IS NULL
    AND (OLD.claimed_at IS NOT NULL OR OLD.due_at IS DISTINCT FROM NEW.due_at))
  EXECUTE FUNCTION notify_due();
-- An open hold given a new end.
CREATE TRIGGER hold_notifies_due AFTER INSERT OR UPDATE ON hold
  FOR EACH ROW WHEN (NEW.hold_state = 'open' AND NEW.hold_until IS NOT NULL)
  EXECUTE FUNCTION notify_due();
CREATE TRIGGER erased_member_notifies_due AFTER INSERT ON erased_member
  FOR EACH ROW EXECUTE FUNCTION notify_due();
CREATE TRIGGER reevaluation_notifies_due AFTER INSERT ON reevaluation
  FOR EACH ROW EXECUTE FUNCTION notify_due();
CREATE TRIGGER watch_reread_notifies_due AFTER INSERT ON watch_reread
  FOR EACH ROW EXECUTE FUNCTION notify_due();
CREATE TRIGGER watch_notifies_due AFTER INSERT OR UPDATE OF stale_at ON watch
  FOR EACH ROW WHEN (NEW.disarmed_at IS NULL AND NEW.stale_at IS NOT NULL)
  EXECUTE FUNCTION notify_due();
CREATE TRIGGER execution_status_notifies_due AFTER UPDATE OF status ON work_plan_execution
  FOR EACH ROW WHEN (OLD.status IS DISTINCT FROM NEW.status)
  EXECUTE FUNCTION notify_due();
CREATE TRIGGER halt_notifies_due AFTER INSERT ON halt
  FOR EACH ROW EXECUTE FUNCTION notify_due();
CREATE TRIGGER safe_mode_notifies_due AFTER INSERT OR UPDATE ON safe_mode
  FOR EACH ROW EXECUTE FUNCTION notify_due();

-- The scheduler's read of the earliest watch whose newest entry passes its
-- currency.
CREATE INDEX watch_stale_first ON watch (stale_at) WHERE disarmed_at IS NULL AND stale_at IS NOT NULL;
