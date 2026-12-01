-- Frozen once committed: never edit, add a new numbered script instead.
-- Idempotent: safe to run against a database that already has these objects.

create schema if not exists tabellarius;

create table if not exists tabellarius.users (
    id uuid primary key,
    subject text not null,
    email text null,
    email_verified boolean not null default false,
    display_name text null,
    created_at timestamptz not null,
    updated_at timestamptz not null,
    last_sign_in_at timestamptz not null,
    constraint uq_users_subject unique (subject)
);

create table if not exists tabellarius.sessions (
    token_hash text primary key,
    user_id uuid not null references tabellarius.users(id) on delete cascade,
    csrf_token text not null,
    id_token_hint text null,
    created_at timestamptz not null,
    expires_at timestamptz not null
);

create index if not exists ix_sessions_user_id on tabellarius.sessions (user_id);
create index if not exists ix_sessions_expires_at on tabellarius.sessions (expires_at);

create table if not exists tabellarius.login_attempts (
    state_hash text primary key,
    nonce text not null,
    pkce_verifier text not null,
    return_url text not null,
    created_at timestamptz not null,
    expires_at timestamptz not null
);

create index if not exists ix_login_attempts_expires_at on tabellarius.login_attempts (expires_at);
