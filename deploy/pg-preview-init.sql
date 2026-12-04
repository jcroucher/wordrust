-- pg-preview initialisation (runs once per container start: its data is tmpfs).
--
-- The superuser (`preview`, from POSTGRES_USER) is used by cms and the builder.
-- Sandbox jobs (test-host) get an unprivileged role with its own database, so
-- untrusted code can't read other change requests' previews or run server-side
-- programs (COPY ... PROGRAM needs superuser).
CREATE ROLE sandbox LOGIN PASSWORD 'sandbox' NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION;
CREATE DATABASE wordrust_sandbox_tests OWNER sandbox;
REVOKE CONNECT ON DATABASE wordrust_preview FROM PUBLIC;
