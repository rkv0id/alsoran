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
    -- The chart this metric is drawn in. Null: a chart of its own.
    chart text,
    -- A person named the chart: what a run declares no longer moves it.
    chart_set boolean not null default false,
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
    -- A long curve is kept as stretches of several points. These hold the points of the
    -- stretch that is not full yet: how many, the sums of x, y and time, the lowest, the highest.
    -- `stride` is only what a curve thinned before 0.2 stood at; it never changes again.
    pn int not null default 0,
    px double precision not null default 0,
    py double precision not null default 0,
    plo double precision,
    phi double precision,
    pt double precision not null default 0,
    -- True while every point came with its time since the run started.
    timed boolean not null default false,
    primary key (run, key)
);

create table if not exists chunk (
    run text not null,
    key text not null,
    no int not null,
    xs double precision[] not null,
    ys double precision[] not null,
    -- Of stretches that stand for several points: each one's lowest and highest. Null while
    -- every point is kept.
    lo double precision[],
    hi double precision[],
    -- Seconds since the run started, of each point or the mean of each stretch.
    ts real[],
    -- How many points each stretch of this chunk stands for. Null in a chunk from before 0.2:
    -- the curve's `stride` then says it.
    every int,
    primary key (run, key, no),
    foreign key (run, key) references curve on delete cascade
);

-- A distribution logged over steps. `seen` counts the snapshots sent, `n` the ones kept.
create table if not exists dist (
    run text not null references run on delete cascade,
    key text not null,
    seen bigint not null default 0,
    n int not null default 0,
    primary key (run, key)
);

-- One kept snapshot: equal bins between `lo` and `hi`. A long series joins neighbours, which
-- re-bins and sums them; `every` says how many snapshots a row stands for.
create table if not exists snapshot (
    run text not null,
    key text not null,
    no int not null,
    every int not null default 1,
    x double precision not null,
    at real,
    count double precision not null,
    lo double precision not null,
    hi double precision not null,
    mean double precision not null,
    bins real[] not null,
    primary key (run, key, no),
    foreign key (run, key) references dist on delete cascade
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

-- Columns added to tables that may already exist: what the minute pass has already told, and
-- the range of a thinned curve's stretches. Checked first, so that a start with nothing to add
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
    if not exists (select 1 from information_schema.columns
                   where table_schema = current_schema() and table_name = 'chunk' and column_name = 'lo') then
        alter table chunk add column lo double precision[], add column hi double precision[];
    end if;
    if not exists (select 1 from information_schema.columns
                   where table_schema = current_schema() and table_name = 'curve' and column_name = 'pn') then
        alter table curve add column pn int not null default 0,
            add column px double precision not null default 0,
            add column py double precision not null default 0,
            add column plo double precision, add column phi double precision;
    end if;
    if not exists (select 1 from information_schema.columns
                   where table_schema = current_schema() and table_name = 'curve' and column_name = 'timed') then
        alter table curve add column pt double precision not null default 0,
            add column timed boolean not null default false;
        alter table chunk add column ts real[], add column every int;
    end if;
    if not exists (select 1 from information_schema.columns
                   where table_schema = current_schema() and table_name = 'metric' and column_name = 'chart') then
        alter table metric add column chart text, add column chart_set boolean not null default false;
    end if;
    -- A chunk's lists are appended to again and again, and numbers like these barely
    -- compress: kept as they are, each append costs Postgres a fifth less work for a quarter
    -- more disk. What is already stored stays as it is until it is next written.
    if exists (select 1 from pg_attribute where attrelid = 'chunk'::regclass
               and attname = 'xs' and attstorage <> 'e') then
        alter table chunk alter column xs set storage external, alter column ys set storage external,
            alter column lo set storage external, alter column hi set storage external,
            alter column ts set storage external;
    end if;
end $$;
create table if not exists told (
    what text primary key,
    at timestamptz not null default now()
);
