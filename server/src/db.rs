//! Two Postgres connections: one for writes, one for reads. Each reconnects on demand
//! and keeps its prepared statements, so a query costs one round trip, not two.

use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{Mutex, MutexGuard};
use tokio_postgres::types::ToSql;
use tokio_postgres::{Client, Error, GenericClient, NoTls, Row, Statement, Transaction};

pub const SCHEMA: &str = include_str!("../schema.sql");

pub type Cache = HashMap<&'static str, Statement>;
pub type Guard<'a> = MutexGuard<'a, Option<Conn>>;
pub type Params<'a> = &'a [&'a (dyn ToSql + Sync)];

pub struct Conn {
    pub client: Client,
    pub cache: Cache,
}

pub struct Db {
    url: String,
    write: Mutex<Option<Conn>>,
    read: Mutex<Option<Conn>>,
}

impl Db {
    pub fn new(url: impl Into<String>) -> Arc<Self> {
        Arc::new(Self {
            url: url.into(),
            write: Mutex::new(None),
            read: Mutex::new(None),
        })
    }

    /// Creates the tables if they are missing. One caller at a time, across processes.
    pub async fn init(&self) -> Result<(), Error> {
        let guard = self.writer().await?;
        let client = &guard.as_ref().expect("connected").client;
        let locked = format!("begin; select pg_advisory_xact_lock(7226); {SCHEMA}; commit;");
        let done = client.batch_execute(&locked).await;
        if done.is_err() {
            let _ = client.batch_execute("rollback").await;
        }
        done
    }

    /// True when Postgres knows the time zone by that name.
    pub async fn knows_zone(&self, zone: &str) -> bool {
        match self.reader().await {
            Ok(guard) => {
                let client = &guard.as_ref().expect("connected").client;
                client
                    .query_one("select now() at time zone $1", &[&zone])
                    .await
                    .is_ok()
            }
            Err(_) => false,
        }
    }

    pub async fn writer(&self) -> Result<Guard<'_>, Error> {
        self.ensure(&self.write).await
    }

    pub async fn reader(&self) -> Result<Guard<'_>, Error> {
        self.ensure(&self.read).await
    }

    async fn ensure<'a>(&self, slot: &'a Mutex<Option<Conn>>) -> Result<Guard<'a>, Error> {
        let mut guard = slot.lock().await;
        if guard.as_ref().is_none_or(|conn| conn.client.is_closed()) {
            let (client, connection) = tokio_postgres::connect(&self.url, NoTls).await?;
            tokio::spawn(async move {
                let _ = connection.await;
            });
            *guard = Some(Conn {
                client,
                cache: Cache::new(),
            });
        }
        Ok(guard)
    }
}

/// Runs queries on a client or a transaction, preparing each statement once per connection.
pub struct Q<'a, C> {
    on: &'a C,
    cache: &'a mut Cache,
}

pub type Tx<'a, 'b> = Q<'a, Transaction<'b>>;

impl<'a, C: GenericClient> Q<'a, C> {
    pub fn new(on: &'a C, cache: &'a mut Cache) -> Self {
        Self { on, cache }
    }

    async fn statement(&mut self, sql: &'static str) -> Result<Statement, Error> {
        if let Some(statement) = self.cache.get(sql) {
            return Ok(statement.clone());
        }
        let statement = self.on.prepare(sql).await?;
        self.cache.insert(sql, statement.clone());
        Ok(statement)
    }

    pub async fn execute(&mut self, sql: &'static str, params: Params<'_>) -> Result<u64, Error> {
        let statement = self.statement(sql).await?;
        self.on.execute(&statement, params).await
    }

    pub async fn query(
        &mut self,
        sql: &'static str,
        params: Params<'_>,
    ) -> Result<Vec<Row>, Error> {
        let statement = self.statement(sql).await?;
        self.on.query(&statement, params).await
    }

    pub async fn query_one(&mut self, sql: &'static str, params: Params<'_>) -> Result<Row, Error> {
        let statement = self.statement(sql).await?;
        self.on.query_one(&statement, params).await
    }

    pub async fn query_opt(
        &mut self,
        sql: &'static str,
        params: Params<'_>,
    ) -> Result<Option<Row>, Error> {
        let statement = self.statement(sql).await?;
        self.on.query_opt(&statement, params).await
    }
}
