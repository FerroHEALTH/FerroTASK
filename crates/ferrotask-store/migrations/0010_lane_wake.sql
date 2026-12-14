-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- The wake-up of the commit, recovery, dispatch and delivery lanes and of
-- the journal publisher
-- (docs/architecture.md section 25.4): a row change that gives a lane work
-- notifies the lane's channel, named as the trigger's argument, once per
-- transaction, so a replica at rest runs no lane transaction while nothing
-- is due. A lane's own claim notifies nothing. No specification governs
-- this: our own design.

CREATE FUNCTION notify_lane() RETURNS trigger
LANGUAGE plpgsql AS $notify$
BEGIN
  PERFORM pg_notify(TG_ARGV[0], '');
  RETURN NULL;
END
$notify$;

-- A commit point that waits, made, retimed or released from its lease, and
-- a halt or safe mode, under which the lane reconciles every point.
CREATE TRIGGER commit_point_notifies_commit AFTER INSERT OR UPDATE ON commit_point
  FOR EACH ROW WHEN (NEW.commit_state IN ('intent', 'commit pending') AND NEW.claimed_until IS NULL)
  EXECUTE FUNCTION notify_lane('ferrotask_commit');
CREATE TRIGGER halt_notifies_commit AFTER INSERT ON halt
  FOR EACH ROW EXECUTE FUNCTION notify_lane('ferrotask_commit');
CREATE TRIGGER safe_mode_notifies_commit AFTER INSERT OR UPDATE ON safe_mode
  FOR EACH ROW EXECUTE FUNCTION notify_lane('ferrotask_commit');

CREATE TRIGGER safe_mode_notifies_recovery AFTER INSERT OR UPDATE ON safe_mode
  FOR EACH ROW EXECUTE FUNCTION notify_lane('ferrotask_recovery');
CREATE TRIGGER restore_epoch_notifies_recovery AFTER INSERT ON restore_epoch
  FOR EACH ROW EXECUTE FUNCTION notify_lane('ferrotask_recovery');

-- A dispatch mark made or re-armed, a cancellation owed or retimed, and
-- what lets a held or halted mark be taken.
CREATE TRIGGER dispatch_due_notifies_dispatch AFTER INSERT OR UPDATE OF held_version ON dispatch_due
  FOR EACH ROW WHEN (NEW.held_version IS NULL)
  EXECUTE FUNCTION notify_lane('ferrotask_dispatch');
CREATE TRIGGER dispatch_notifies_dispatch AFTER INSERT OR UPDATE OF cancel_next_at ON dispatch
  FOR EACH ROW WHEN (NEW.cancel_state = 'owed')
  EXECUTE FUNCTION notify_lane('ferrotask_dispatch');
CREATE TRIGGER halt_notifies_dispatch AFTER INSERT ON halt
  FOR EACH ROW EXECUTE FUNCTION notify_lane('ferrotask_dispatch');
CREATE TRIGGER safe_mode_notifies_dispatch AFTER INSERT OR UPDATE ON safe_mode
  FOR EACH ROW EXECUTE FUNCTION notify_lane('ferrotask_dispatch');
CREATE TRIGGER setting_notifies_dispatch AFTER INSERT ON setting
  FOR EACH ROW EXECUTE FUNCTION notify_lane('ferrotask_dispatch');
CREATE TRIGGER execution_status_notifies_dispatch AFTER UPDATE OF status ON work_plan_execution
  FOR EACH ROW WHEN (OLD.status = 'suspended' AND NEW.status IS DISTINCT FROM OLD.status)
  EXECUTE FUNCTION notify_lane('ferrotask_dispatch');

-- An event recorded, a subscription or an execution to track, and a
-- delivery retimed.
CREATE TRIGGER history_notifies_delivery AFTER INSERT ON history
  FOR EACH ROW EXECUTE FUNCTION notify_lane('ferrotask_delivery');
CREATE TRIGGER event_subscription_notifies_delivery AFTER INSERT ON event_subscription
  FOR EACH ROW EXECUTE FUNCTION notify_lane('ferrotask_delivery');
CREATE TRIGGER event_subscription_subject_notifies_delivery AFTER INSERT ON event_subscription_subject
  FOR EACH ROW EXECUTE FUNCTION notify_lane('ferrotask_delivery');
CREATE TRIGGER execution_notifies_delivery AFTER INSERT ON work_plan_execution
  FOR EACH ROW EXECUTE FUNCTION notify_lane('ferrotask_delivery');
CREATE TRIGGER event_delivery_notifies_delivery AFTER UPDATE OF next_attempt_at ON event_delivery
  FOR EACH ROW EXECUTE FUNCTION notify_lane('ferrotask_delivery');

-- A journal entry written, which the publisher appends to the sink.
CREATE TRIGGER journal_outbox_notifies_journal AFTER INSERT ON journal_outbox
  FOR EACH ROW EXECUTE FUNCTION notify_lane('ferrotask_journal');
