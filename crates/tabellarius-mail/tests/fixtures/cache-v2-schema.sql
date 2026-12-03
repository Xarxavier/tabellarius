-- Version 2 of the local mail store schema, frozen as it shipped (fixture of the 2 -> 3 migration test).
create table if not exists folders (
    account_id text not null,
    role text not null,
    remote_id text not null,
    uid_validity integer,
    highest_modseq integer,
    delta_link text,
    primary key (account_id, role)
);
create table if not exists messages (
    id integer primary key autoincrement,
    account_id text not null,
    folder text not null,
    uid integer,
    remote_id text,
    message_id text,
    date integer not null,
    from_name text not null default '',
    from_email text not null default '',
    to_text text not null default '',
    cc_text text not null default '',
    subject text not null default '',
    size integer not null default 0,
    unread integer not null default 0,
    flagged integer not null default 0,
    local_only integer not null default 0,
    pending integer not null default 0,
    preview text not null default '',
    inspection text,
    draft_text text,
    raw blob,
    raw_size integer not null default 0
);
create index if not exists messages_list on messages (account_id, folder, date desc);
create unique index if not exists messages_uid on messages (account_id, folder, uid) where uid is not null;
create unique index if not exists messages_remote on messages (account_id, remote_id) where remote_id is not null;
create index if not exists messages_message_id on messages (account_id, message_id);
create table if not exists meta (
    key text primary key,
    value integer not null
);
create table if not exists accounts (
    id text primary key,
    position integer not null,
    config text not null
);
create table if not exists trusted_senders (
    account_id text not null,
    address text not null,
    added_at integer not null,
    primary key (account_id, address)
);
