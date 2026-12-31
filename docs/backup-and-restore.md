<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Backup and restore

This page is the operator's procedure for backing up FerroTASK's store and
restoring it. The design of record is `docs/architecture.md` section 25.1,
with the journal, the restore epoch and erasure in section 8.5 and the
change feed in section 9.3. No specification governs any of it: it is
FerroTASK's own design.

## What the deployment must provide

- **Point-in-time recovery of the store.** Take base backups of the
  PostgreSQL store and archive its WAL. Keep them for the backup horizon of
  the `retention` runtime setting, 35 days by default. That horizon is also
  how long an erasure takes to be complete in the backups.
- **Keys outside the backup.** The key-encryption key, the anchor key, the
  three journal keys, the lookup keys and the digest keys live in the secret
  store, never in the database or its backups.
- **The journal certificates.** Make each role's journal key with
  `ferrotask keys journal-key --role application`, `--role privacy` and
  `--role signer`, then write their certificates into one file with
  `cat <the three key files> | ferrotask keys journal-certificates`, and
  name that file in `[keys] journal_certificates_file`. `serve` verifies
  the replay of a restore against it, and refuses to start without it.
  When you change a journal key, keep the certificate of the former key in
  the file beside the new one, until the backup horizon has passed and the
  sink holds no entry signed with it. Without it, those entries do not verify
  and safe mode cannot be lifted.
- **An append-only sink.** The published-head sink of `[journal.sink]` is a
  directory on an append-only file system or a bucket with object lock in
  compliance mode. It is outside the store and is never restored.
- **Fencing on failover.** On any failover, fence the old primary before the
  standby is promoted, through the cluster manager or by revoking its network
  or storage access. FerroTASK cannot see an unfenced old primary. Its
  commits after the promotion fork the journal, and the deployment then stays
  in safe mode until the signer resolves the fork.
- **A CDR with a positioned change feed.** The CDR must serve its change feed
  from a named position (`?after=<seq>`), as the reference CDR does. An
  `erase` event that waited out a sink outage is then read again from the
  restored position. On a CDR without one, such an event is lost with the
  store until a reconciliation or a privacy-role request finds the EHR.
- **CDR change-feed retention.** Set the CDR's `[record.change_feed]
  retention` to at least the backup horizon plus a week. The reference CDR's
  default is `42d`. A shorter retention answers `410` to a replay, which
  FerroTASK reports as the degraded `cdr_feed_gap` readiness indicator and
  covers by an AQL reconciliation.

## Restoring

1. **Restore the store.** Recover the PostgreSQL store to the point you
   choose. Do not start `ferrotask serve` yet.
2. **Sign the restore epoch.** As the signer role, run `ferrotask
   restore-anchor`. It signs and publishes the restore epoch, supersedes the
   published heads the restored store lacks, and enters safe mode. If the
   sink is lost too, do [A lost journal](#a-lost-journal) first. Run it
   after every restore of any kind, a snapshot that kept the cluster
   identity included. When a running server found the restore itself, as
   after an automatic failover, it is already in safe mode; run
   `restore-anchor` then.
3. **Start the server.** `ferrotask serve` starts in safe mode: the global
   halt is on, A2b is suspended, no timer fires and the API still answers.
   The server replays the journal entries of the lost window from the sink,
   each verified against its role's certificate in `[keys]
   journal_certificates_file`; an entry under another role's key, with a broken
   chain or for an OPT the CDR now serves with another hash is refused and
   the restore report lists it. The replay stops at an entry under a key with no
   certificate in that file, and no later entry is replayed, erasures included,
   until you name the certificate or accept the entry by name. The restore report
   says at which entry, under which key, and how many erased patients can be read
   meanwhile ([When the lift is refused](#when-the-lift-is-refused)).
   It scans the change feed for `erase` events and journals them once the
   replay is complete. It checks each engine commit point against the CDR
   by its key and holds a point it does not find. It reads the executions
   the CDR shows committed since the restore point that the store does not
   hold, and records them as lost. It records as completed each open task
   the CDR shows done in the lost window. It then recomputes the timers of
   every execution not ended from its state, once per safe mode: each due
   instant is derived again from the definition, the live scopes and the
   instant each record was reached, so no timer of a scope left in the lost
   window is armed again. The recomputed timers fire only after the lift.
   Let no user in before step 4 is done: until then the API shows patients who
   were erased after the backup. While the replay waits at an entry, no new
   erasure can be made either.
4. **Replay the erasures.** As the privacy role, run `ferrotask erasure
   replay` once the journal replay is complete. It queues again each
   erasure request and confirmation of the lost window, and each erasure the
   sink holds from any time whose patient the store can still read, applies each
   candidate decision, drains the erasure queue and journals its
   completion, once per safe mode. An entry whose subject key the restored
   store does not hold is named, and the restore report lists it: make
   that request again by EHR id with `ferrotask erasure run --ehr`.
   A request made just before the store was lost can be missing from the
   sink as well, and the report cannot name it: compare your own register
   of requests with the window the report states, and run them again.
5. **Sign the lost executions.** As the signer role, run `ferrotask
   restore-anchor --lost-instances`. It signs the lost-instance record of the
   epoch.
6. **Read the restore report.** As the application role, run `ferrotask
   restore-report`. It states the epoch and the lost window, the journal
   replay and any entry it refused, the changes lost with the store, the
   erasure replay, the held commit points, the timers recomputed, the lost
   executions and any entry a fork record superseded. It names no EHR id and no clinical value.
7. **Lift safe mode.** A clinical approver or an administrator sends
   `DELETE /ferrotask/rest/openehr/v1/halt/safe_mode`. In safe mode the
   server reads the whole sink by itself, and the restore report says to which
   entry. The lift compares that with the sink's last entry. When something is still missing it answers `409`,
   changes nothing and says what; see
   [When the lift is refused](#when-the-lift-is-refused). A halt the replay
   re-applied stays on until it is released on its own. After the lift the
   timers fire in due order and the change feed is read again from the
   restored position.

After the lift, a clinical approver or an administrator releases or
discards each held commit point. One held with the class `restored` may be
an entry that somebody deleted for good or restricted in the CDR: look in the
patient's record before you release it. These points are held in the same
way when the CDR shows nothing of them:

- each point that was in the backup, also one you released before the restore;
- each new engine commit of a plan that ran before the restore, until it ends;
- each unattended score whose newest input is older than the restore.

While a point waits, the page of its execution and the record of its task say
that the document is not in the record yet.

A discarded point is never written, and the mark on its task ends with it: the
task then reads as completed, and nothing there says that its document will
never come. Tell the people who rely on that document.

An unattended score is written once for the same data, value and module. If
somebody deleted one, FerroTASK does not write it again until one of these
changes, also after a restore. If it was deleted by mistake, restore it in the
CDR. When another score has taken its place since and the first value is right
again, FerroTASK writes it once more, so the newest score is the right one. One
case escapes this: a score written and overtaken within the lost window alone.
Its value can stay the newest until the patient's data changes.

A held score names its decision record and no patient. `GET
/decision_record/{uid}` answers the record, for a caller with the scope
`user/evaluation-*.r` and access to that patient's EHR.

The operator decides whether to start a new execution for each lost one.

## When the lift is refused

The `409` answer holds one of these texts. Do what stands beside it, then send
the lift again.

| You see | You do |
|---|---|
| `the journal replay of safe mode is not complete` | Wait for the server's replay; `ferrotask restore-report` says how far it is. |
| `the restore epoch is not written yet`, or `the store lacks a chain head of the newest published checkpoint` | As the signer role: `ferrotask restore-anchor`. |
| `no server has read the journal sink to its last entry yet` | Run `ferrotask restore-report` until it says that the sink is read to its end. A large sink takes longer. |
| `the journal sink holds other entries than this store from entry N on` | Two servers wrote the journal, or the store was restored while the sink could not be read. In the second case nothing needs comparing. In the first, compare the rows of `journal_outbox` from sequence N with the sink's records of the same `seq`; no command shows them side by side. Then, as the signer role: `ferrotask journal resolve-fork`. Wait for the replay and run `ferrotask erasure replay`. |
| `N erased patients can be read in this store` | As the privacy role: `ferrotask erasure replay`. If it answers `the erasure replay of this safe mode is complete`: `ferrotask erasure run --pending`. |
| `entry N of the journal sink is signed under the journal key K, which has no certificate here` | The recovery waits at entry N, and the text says how many patients whose erasure an entry from N on names can still be read. Put the certificate of the key with fingerprint K back in the file of `[keys] journal_certificates_file`. If you no longer have it, accept the entry by name as in [A lost journal](#a-lost-journal). After either, restart every server, wait for its replay and run `ferrotask erasure replay`. |
| `the journal in the sink does not verify` | See [A lost journal](#a-lost-journal). |
| `entry N of the journal sink verifies and is not in force in this store` | It was refused by a replay, or came into the sink after this safe mode began and the store went back behind it. Accept it by name as in [A lost journal](#a-lost-journal), and make its change again: the command prints its type. |
| `the journal sink lacks entry N` | Put the whole sink back. If you cannot, see [A lost journal](#a-lost-journal). |

A `503` says that the sink's last entry cannot be read: bring the sink back first.

## A lost journal

The sink is empty, is an older copy, or holds an entry that does not verify.
Nothing then says which patients were erased. Look for the sink first: put a
whole copy back and the lift goes on as usual. Only when there is none:

1. Point `[journal.sink]` at the empty or older sink; leave it as it is when the
   sink only holds an entry that does not verify or is not in force. Run as the signer role:

   ```sh
   ferrotask journal accept-gap --by "<name>" --reason "<why>"
   ```

   It changes nothing. It prints from which time nothing says what was erased,
   each entry that does not verify with the type it claims to be, and each entry
   an earlier replay refused that is now in neither the sink nor the store. When it
   answers `the journal in the sink is broken`, an entry is missing inside the
   sink: point `[journal.sink]` at an empty one and run it again. Do the same when
   it answers `neither the sink nor this store holds entry N`, and keep the older
   copy.
2. Give that to the person who decides, the privacy officer as a rule. That
   person accepts this: a patient erased between that time and now can be read
   again, and stays readable until you find the request in your own register
   and run it again. A request that is not in your register is not found.
   FerroTASK does not check that you ran them before the lift.
3. Run the same command with `--apply`. FerroTASK does not check the name. It
   records what was typed, with the reason, signed with the signer's key. It
   prints `accepted at entry N`, and the store is in safe mode.
4. Restart every server, so that none goes on from the old sink.
5. Run each request of that time again with `ferrotask erasure run --ehr`, and
   `ferrotask erasure reconcile` for the EHRs the CDR deleted. When it answers
   that the store is in safe mode, wait until `ferrotask restore-report` says
   `journal replay complete`.
6. Go on with step 2 of [Restoring](#restoring). The restore report names the
   accepted gap.

Never put the old sink back after that: the journal has gone on without it, and
FerroTASK does not read what only the old one holds.

FerroTASK cannot see that a sink is an older copy when it still holds every
entry the restored store published. The lift then goes through, and the erasures
made after the copy are not known. Object lock in compliance mode prevents this.
If you ever put a copy of the sink in place, run every request since that copy
again from your own register.

An acceptance counts for one safe mode. After a later restore the lift asks
again for an entry that still does not verify.

## A commit that ended after an erasure

The log and the journal name it as `commit_after_erasure`, with
`reached_cdr`. `yes`: the CDR holds an entry whose commit had not ended when
the patient was erased. It was written shortly before or after the erasure.
`unknown`: it may hold one. The id does not find the entry in the CDR. Look up
in your own register which request was carried out just before the entry's
time, and check that patient's EHR in the CDR. When the erasure came from the
CDR's own `erase` event, it is not in your register; the CDR has then deleted
the EHR. Whether the entry stays there is decided under the CDR's own rules;
FerroTASK never deletes it.
