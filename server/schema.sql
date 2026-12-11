-- alsoran schema. Applied at start; every statement is safe to repeat.

create table if not exists project (
    id bigserial primary key,
    name text not null unique,
    title text,
    note text,
    page text,
    created timestamptz not null default now(),
    deleted timestamptz
);

create table if not exists experiment (
    id bigserial primary key,
    project bigint not null references project,
    name text not null,
    title text,
    note text,
    conclusion text,
    baseline text,
    page text,
    created timestamptz not null default now(),
    deleted timestamptz,
    unique (project, name)
);

create table if not exists metric (
    experiment bigint not null references experiment,
    key text not null,
    kind text not null,
    seq int not null,
    unit text,
    x_label text,
    summary text not null default 'last',
    read_at double precision[],
    primary key (experiment, key)
);

create table if not exists run (
    id text primary key,
    experiment bigint not null references experiment,
    variant text not null default 'default',
    repeat jsonb,
    status text not null,
    reason text,
    started timestamptz not null default now(),
    ended timestamptz,
    last_seen timestamptz not null default now(),
    next_line bigint not null default 0,
    host text,
    env jsonb,
    commit_id text,
    dirty boolean,
    command text,
    data_version text,
    config jsonb,
    config_hash text,
    note text,
    set_aside boolean not null default false,
    refused int not null default 0,
    silent_after int,
    beats boolean not null default true,
    deleted timestamptz
);

create index if not exists run_experiment on run (experiment);
create index if not exists run_live on run (status) where status in ('running', 'silent');

create table if not exists number (
    run text not null references run on delete cascade,
    key text not null,
    value double precision not null,
    primary key (run, key)
);

create table if not exists curve (
    run text not null references run on delete cascade,
    key text not null,
    n int not null default 0,
    stride int not null default 1,
    seen bigint not null default 0,
    vlast double precision,
    vmin double precision,
    vmax double precision,
    primary key (run, key)
);

create table if not exists chunk (
    run text not null,
    key text not null,
    no int not null,
    xs double precision[] not null,
    ys double precision[] not null,
    primary key (run, key, no),
    foreign key (run, key) references curve on delete cascade
);

-- A file belongs to one run, one experiment or one project. Its bytes live in the object
-- store under "f/<id>"; replacing a path keeps the id and writes over the object.
create table if not exists file (
    id bigserial primary key,
    run text references run(id) on delete cascade,
    experiment bigint references experiment(id) on delete cascade,
    project bigint references project(id) on delete cascade,
    path text not null,
    bytes bigint not null,
    kind text not null,
    by_run boolean not null default false,
    created timestamptz not null default now(),
    check (num_nonnulls(run, experiment, project) = 1)
);
create unique index if not exists file_run on file (run, path) where run is not null;
create unique index if not exists file_experiment on file (experiment, path) where experiment is not null;
create unique index if not exists file_project on file (project, path) where project is not null;

-- What the minute pass has already told, so that each thing is told once.
-- Added to tables that may already exist. Checked first, so that a start with nothing to add
-- takes no lock on a table in use.
do $$
begin
    if not exists (select 1 from information_schema.columns
                   where table_schema = current_schema() and table_name = 'run' and column_name = 'told') then
        alter table run add column told timestamptz;
    end if;
    if not exists (select 1 from information_schema.columns
                   where table_schema = current_schema() and table_name = 'experiment' and column_name = 'quiet_told') then
        alter table experiment add column quiet_told timestamptz;
    end if;
end $$;
create table if not exists told (
    what text primary key,
    at timestamptz not null default now()
);
