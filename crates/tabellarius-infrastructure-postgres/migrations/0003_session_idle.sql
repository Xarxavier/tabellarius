-- Frozen once committed: never edit, add a new numbered script instead.
-- Idle timeout: sessions remember their last authenticated request.

alter table tabellarius.sessions add column if not exists last_seen_at timestamptz not null default now();

create index if not exists ix_sessions_last_seen_at on tabellarius.sessions (last_seen_at);
