-- Frozen once committed: never edit, add a new numbered script instead.
-- Opt-in anonymous usage statistics. No IP address, User-Agent or account data is stored.

create table if not exists tabellarius.telemetry_installs (
    install_id uuid primary key,
    first_seen_at timestamptz not null,
    last_seen_at timestamptz not null,
    version varchar(64) not null,
    os varchar(16) not null
);

create index if not exists ix_telemetry_installs_last_seen_at on tabellarius.telemetry_installs (last_seen_at);

create table if not exists tabellarius.telemetry_sessions (
    session_id uuid primary key,
    install_id uuid not null references tabellarius.telemetry_installs(install_id) on delete cascade,
    version varchar(64) not null,
    os varchar(16) not null,
    opened_at timestamptz not null,
    last_seen_at timestamptz not null,
    closed_at timestamptz null
);

create index if not exists ix_telemetry_sessions_install_id on tabellarius.telemetry_sessions (install_id);
create index if not exists ix_telemetry_sessions_last_seen_at on tabellarius.telemetry_sessions (last_seen_at);
