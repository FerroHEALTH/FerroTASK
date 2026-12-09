-- SPDX-FileCopyrightText: Cadasto B.V.
-- SPDX-License-Identifier: BUSL-1.1
--
-- The four database roles of docs/architecture.md section 8.5. Each is a
-- group role without a login: a deployment grants it to the login role of
-- the process that does its work, each with its own credential. The schema
-- owner that runs these migrations needs CREATEROLE. No specification
-- governs this: our own design.

DO $roles$
DECLARE
  role_name text;
BEGIN
  FOREACH role_name IN ARRAY ARRAY[
    'ferrotask_application',
    'ferrotask_signer',
    'ferrotask_retention',
    'ferrotask_privacy'
  ] LOOP
    IF NOT EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = role_name) THEN
      EXECUTE format('CREATE ROLE %I NOLOGIN', role_name);
    END IF;
  END LOOP;
END
$roles$;

GRANT USAGE ON SCHEMA public
  TO ferrotask_application, ferrotask_signer, ferrotask_retention, ferrotask_privacy;
