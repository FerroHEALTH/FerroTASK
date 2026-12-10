-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- A history row expires at its recording instant plus the period the
-- current `retention` runtime setting gives its table group, artefact kind
-- and data category (docs/architecture.md sections 8.1, 8.5 and 25.11), so
-- a changed period applies to the next purge. The purge and the anchor
-- policies test the one function. No specification governs this: our own
-- design.

-- Whether `entry` is past its retention under the latest approved `retention`
-- setting: the longest period of every entry whose set fields all match the
-- row, or the default period when none matches. With no approved row, or a
-- row of a schema version this function does not read, nothing expires.
CREATE FUNCTION history_expired(entry history) RETURNS boolean
LANGUAGE sql STABLE
BEGIN ATOMIC
  SELECT coalesce((
    SELECT CASE WHEN latest.schema_version = 1 THEN
      entry.recorded_at + make_interval(days => coalesce(
        (
          SELECT max((period ->> 'days')::integer)
          FROM jsonb_array_elements(latest.value -> 'periods') AS period
          WHERE (period ->> 'table_group' IS NULL OR period ->> 'table_group' =
                  CASE WHEN entry.event_kind = 'decision_record' THEN 'decision_record' ELSE 'history' END)
            AND (period ->> 'artefact_kind' IS NULL OR period ->> 'artefact_kind' = entry.artefact_kind)
            AND (period ->> 'data_category' IS NULL OR period ->> 'data_category' = entry.data_category)
        ),
        (latest.value ->> 'default_days')::integer
      )) < clock_timestamp()
    END
    FROM (
      SELECT schema_version, value FROM setting
      WHERE setting_group = 'retention' AND state = 'approved'
      ORDER BY id DESC LIMIT 1
    ) AS latest
  ), false);
END;

DROP POLICY history_purge ON history;
CREATE POLICY history_purge ON history FOR DELETE
  TO ferrotask_retention
  USING (
    history_expired(history)
    AND EXISTS (
      SELECT FROM history_anchor anchor
      WHERE anchor.instance_id = history.instance_id
        AND history.seq BETWEEN anchor.first_seq AND anchor.last_seq
        AND anchor.first_seq = (
          SELECT min(oldest.seq) FROM history oldest
          WHERE oldest.instance_id = history.instance_id
        )
    )
  );

DROP POLICY history_anchor_sign ON history_anchor;
CREATE POLICY history_anchor_sign ON history_anchor FOR INSERT
  TO ferrotask_signer
  WITH CHECK (
    first_seq = (
      SELECT min(oldest.seq) FROM history oldest
      WHERE oldest.instance_id = history_anchor.instance_id
    )
    AND head_hash = (
      SELECT cut.chain_hash FROM history cut
      WHERE cut.instance_id = history_anchor.instance_id
        AND cut.seq = history_anchor.last_seq
    )
    AND NOT EXISTS (
      SELECT FROM history kept
      WHERE kept.instance_id = history_anchor.instance_id
        AND kept.seq BETWEEN history_anchor.first_seq AND history_anchor.last_seq
        AND NOT history_expired(kept)
    )
  );

ALTER TABLE history DROP COLUMN retain_until;

-- The signer reads the periods its anchor policy tests.
GRANT SELECT ON setting TO ferrotask_signer;
