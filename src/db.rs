//! Engine-neutral data model plus the [`Conn`] enum that dispatches to a native driver.
//!
//! Every driver speaks its server's own wire protocol from Rust (no JDBC, no ODBC, no
//! external client libraries), and introspects through version-aware catalog queries.
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use crate::drivers::{mongo, mysql, postgres, redis, sqlite};

pub const MEMORY: &str = ":memory:";
pub const DEFAULT_SQL: &str = "-- Explore your local workspace\nSELECT id, name, email, country, plan\nFROM customers\nORDER BY id;";
pub const ORDERS_SQL: &str = "SELECT o.id, c.name AS customer, o.total, o.status\nFROM orders o\nJOIN customers c ON c.id = o.customer_id\nORDER BY o.total DESC;";

/// The database engine behind a data source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Sqlite,
    Postgres,
    #[serde(rename = "mysql")]
    MySql,
    #[serde(rename = "mariadb")]
    MariaDb,
    Mongo,
    Redis,
}

impl Kind {
    /// Order used by the "Data Source" menu.
    pub const ALL: [Kind; 6] = [
        Kind::Postgres,
        Kind::MySql,
        Kind::MariaDb,
        Kind::Mongo,
        Kind::Redis,
        Kind::Sqlite,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Sqlite => "SQLite",
            Kind::Postgres => "PostgreSQL",
            Kind::MySql => "MySQL",
            Kind::MariaDb => "MariaDB",
            Kind::Mongo => "MongoDB",
            Kind::Redis => "Redis",
        }
    }

    pub fn default_port(self) -> u16 {
        match self {
            Kind::Sqlite => 0,
            Kind::Postgres => 5432,
            Kind::MySql | Kind::MariaDb => 3306,
            Kind::Mongo => 27017,
            Kind::Redis => 6379,
        }
    }

    pub fn default_user(self) -> &'static str {
        match self {
            Kind::Postgres => "postgres",
            Kind::MySql | Kind::MariaDb => "root",
            _ => "",
        }
    }

    /// Networked engines are configured with host/port instead of a file.
    pub fn is_remote(self) -> bool {
        self != Kind::Sqlite
    }

    pub fn is_sql(self) -> bool {
        !matches!(self, Kind::Mongo | Kind::Redis)
    }

    pub fn object_word(self) -> &'static str {
        match self {
            Kind::Mongo => "collections",
            Kind::Redis => "keys",
            _ => "tables",
        }
    }

    pub fn quote(self, ident: &str) -> String {
        match self {
            Kind::MySql | Kind::MariaDb => format!("`{}`", ident.replace('`', "``")),
            _ => format!("\"{}\"", ident.replace('"', "\"\"")),
        }
    }

    /// Quotes a table id (`schema.table`, or just `table` for SQLite).
    pub fn quote_path(self, id: &str) -> String {
        match (self, id.split_once('.')) {
            (Kind::Sqlite, _) | (_, None) => self.quote(id),
            (_, Some((schema, table))) => format!("{}.{}", self.quote(schema), self.quote(table)),
        }
    }

    /// The console text that shows the contents of one table / collection / key.
    pub fn browse(self, id: &str, limit: usize) -> String {
        match self {
            Kind::Sqlite | Kind::Postgres | Kind::MySql | Kind::MariaDb => {
                format!("SELECT *\nFROM {}\nLIMIT {limit};", self.quote_path(id))
            }
            Kind::Mongo => {
                let (db, coll) = id.split_once('.').unwrap_or(("", id));
                format!(
                    "use {db}\ndb.getCollection({}).find({{}}).limit({limit})",
                    serde_json::Value::String(coll.into())
                )
            }
            Kind::Redis => {
                let (db, key) = id.split_once('.').unwrap_or(("db0", id));
                let index = db.trim_start_matches("db");
                format!(
                    "SELECT {index}\nBROWSE {}",
                    serde_json::Value::String(key.into())
                )
            }
        }
    }

    pub fn database_hint(self) -> &'static str {
        match self {
            Kind::Redis => "Database index, default 0",
            Kind::Postgres => "Default: the user name",
            Kind::Mongo => "Optional default database",
            _ => "Optional; empty shows all databases",
        }
    }

    pub fn supports_rename(self, is_view: bool) -> bool {
        match self {
            Kind::Sqlite => !is_view,
            Kind::Postgres | Kind::MySql | Kind::MariaDb | Kind::Redis => true,
            Kind::Mongo => !is_view,
        }
    }

    /// Statement that renames the object `id` to the bare name `new`.
    pub fn rename_text(self, id: &str, new: &str) -> String {
        let (schema, label) = id.split_once('.').unwrap_or(("", id));
        match self {
            Kind::Sqlite => format!(
                "ALTER TABLE {} RENAME TO {}",
                self.quote(id),
                self.quote(new)
            ),
            Kind::Postgres => format!(
                "ALTER TABLE {} RENAME TO {}",
                self.quote_path(id),
                self.quote(new)
            ),
            Kind::MySql | Kind::MariaDb => format!(
                "RENAME TABLE {} TO {}",
                self.quote_path(id),
                self.quote_path(&format!("{schema}.{new}"))
            ),
            Kind::Mongo => format!(
                "use {schema}\ndb.getCollection({}).renameCollection({})",
                serde_json::Value::String(label.into()),
                serde_json::Value::String(new.into())
            ),
            Kind::Redis => format!(
                "SELECT {}\nRENAME {} {}",
                schema.trim_start_matches("db"),
                serde_json::Value::String(label.into()),
                serde_json::Value::String(new.into())
            ),
        }
    }

    /// Statement that deletes the object `id`.
    pub fn drop_text(self, id: &str, is_view: bool) -> String {
        let (schema, label) = id.split_once('.').unwrap_or(("", id));
        match self {
            Kind::Sqlite | Kind::Postgres | Kind::MySql | Kind::MariaDb => format!(
                "DROP {} {}",
                if is_view { "VIEW" } else { "TABLE" },
                self.quote_path(id)
            ),
            Kind::Mongo => format!(
                "use {schema}\ndb.getCollection({}).drop()",
                serde_json::Value::String(label.into())
            ),
            Kind::Redis => format!(
                "SELECT {}\nDEL {}",
                schema.trim_start_matches("db"),
                serde_json::Value::String(label.into())
            ),
        }
    }

    pub fn console_hint(self) -> &'static str {
        match self {
            Kind::Mongo => "// Example: db.getCollection(\"users\").find({}).limit(10)\nshow dbs",
            Kind::Redis => "# Example: SCAN 0 MATCH user:* COUNT 100\nPING",
            _ => "",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Ssl {
    Disable,
    #[default]
    Prefer,
    Require,
}

/// A data source shown in the Database Explorer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DataSource {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub kind: Kind,
    /// SQLite only: `None` is the built-in demo database, otherwise a file path or `:memory:`.
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub password: String,
    /// Default database (Postgres / MySQL / MariaDB / MongoDB) or database index (Redis).
    #[serde(default)]
    pub database: String,
    /// Optional full connection URL; overrides host/port for MongoDB and Redis.
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub ssl: Ssl,
    /// Extra schemas / databases to introspect besides the default one.
    #[serde(default)]
    pub schemas: Vec<String>,
}

impl DataSource {
    pub fn demo() -> Self {
        Self::blank(1, "Demo", Kind::Sqlite)
    }

    pub fn blank(id: u64, name: impl Into<String>, kind: Kind) -> Self {
        Self {
            id,
            name: name.into(),
            kind,
            path: None,
            read_only: false,
            host: if kind.is_remote() {
                "localhost".into()
            } else {
                String::new()
            },
            port: kind.default_port(),
            user: kind.default_user().into(),
            password: String::new(),
            database: String::new(),
            url: String::new(),
            ssl: Ssl::Prefer,
            schemas: Vec::new(),
        }
    }

    pub fn location(&self) -> String {
        if self.kind.is_remote() {
            if !self.url.is_empty() {
                return redact_url(&self.url);
            }
            return format!("{}:{}", self.host, self.port);
        }
        match &self.path {
            None => "built-in demo".into(),
            Some(path) => path.clone(),
        }
    }
}

/// Hides the password in `scheme://user:password@host` for display.
pub fn redact_url(url: &str) -> String {
    match (url.find("://"), url.rfind('@')) {
        (Some(scheme), Some(at)) if at > scheme + 3 => {
            let credentials = &url[scheme + 3..at];
            match credentials.split_once(':') {
                Some((user, _)) => format!("{}{}:***{}", &url[..scheme + 3], user, &url[at..]),
                None => url.to_owned(),
            }
        }
        _ => url.to_owned(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Limits {
    pub row_limit: usize,
    pub timeout_secs: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            row_limit: 500,
            timeout_secs: 10,
        }
    }
}

#[derive(Clone, Debug)]
pub struct QueryResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub elapsed: Duration,
    pub truncated: bool,
}

impl QueryResult {
    pub fn csv(&self) -> String {
        rows_csv(&self.columns, self.rows.iter())
    }
}

pub fn rows_csv<'a>(columns: &'a [String], rows: impl Iterator<Item = &'a Vec<String>>) -> String {
    fn escape(value: &str) -> String {
        format!("\"{}\"", value.replace('"', "\"\""))
    }
    std::iter::once(columns)
        .chain(rows.map(Vec::as_slice))
        .map(|row| row.iter().map(|v| escape(v)).collect::<Vec<_>>().join(","))
        .collect::<Vec<_>>()
        .join("\r\n")
}

pub enum Outcome {
    Rows(QueryResult),
    Done { message: String, elapsed: Duration },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ObjectKind {
    Table,
    View,
}

#[derive(Clone, Debug)]
pub struct ColumnInfo {
    pub name: String,
    pub ty: String,
    pub primary_key: bool,
    pub not_null: bool,
    pub default: Option<String>,
    pub auto_increment: bool,
}

#[derive(Clone, Debug)]
pub struct IndexInfo {
    pub name: String,
    pub columns: Vec<String>,
    pub unique: bool,
    pub primary: bool,
}

#[derive(Clone, Debug)]
pub struct ForeignKeyInfo {
    pub columns: Vec<String>,
    pub target: String,
    pub target_columns: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct TableInfo {
    /// Unique within the data source: `schema.table`, or just `table` for SQLite.
    pub name: String,
    /// What the tree shows.
    pub label: String,
    /// Namespace folder: schema / database / `db0`.
    pub schema: String,
    pub kind: ObjectKind,
    pub system: bool,
    pub columns: Vec<ColumnInfo>,
    /// `PRIMARY` plus unique constraints.
    pub keys: Vec<IndexInfo>,
    /// Every index, including the primary key.
    pub indexes: Vec<IndexInfo>,
    pub foreign_keys: Vec<ForeignKeyInfo>,
    pub ddl: String,
    /// Extra one-line description (redis type, …).
    pub note: String,
}

impl TableInfo {
    pub fn new(schema: &str, label: &str, kind: ObjectKind, qualified: bool) -> Self {
        Self {
            name: if qualified {
                format!("{schema}.{label}")
            } else {
                label.to_owned()
            },
            label: label.to_owned(),
            schema: schema.to_owned(),
            kind,
            system: false,
            columns: Vec::new(),
            keys: Vec::new(),
            indexes: Vec::new(),
            foreign_keys: Vec::new(),
            ddl: String::new(),
            note: String::new(),
        }
    }
}

pub struct TestReport {
    pub version: String,
    pub elapsed: Duration,
    pub note: Option<&'static str>,
}

/// Expands a leading `~` so users can type `~/data/app.db`.
pub fn expand(path: &str) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(rest),
        None => PathBuf::from(path),
    }
}

pub fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_owned())
}

/// An open connection to any supported engine.
pub enum Conn {
    Sqlite(Connection),
    Postgres(postgres::Pg),
    MySql(mysql::My),
    Mongo(mongo::Mongo),
    Redis(redis::Redis),
}

pub fn open(source: &DataSource) -> Result<Conn, String> {
    Ok(match source.kind {
        Kind::Sqlite => Conn::Sqlite(sqlite::open(source)?),
        Kind::Postgres => Conn::Postgres(postgres::connect(source)?),
        Kind::MySql | Kind::MariaDb => Conn::MySql(mysql::connect(source)?),
        Kind::Mongo => Conn::Mongo(mongo::connect(source)?),
        Kind::Redis => Conn::Redis(redis::connect(source)?),
    })
}

/// Checks a data source (for SQLite without creating missing files).
pub fn test(source: &DataSource) -> Result<TestReport, String> {
    if source.kind == Kind::Sqlite {
        return sqlite::test(source);
    }
    let start = std::time::Instant::now();
    let conn = open(source)?;
    Ok(TestReport {
        version: conn.version(),
        elapsed: start.elapsed(),
        note: None,
    })
}

impl Conn {
    pub fn version(&self) -> String {
        match self {
            Conn::Sqlite(_) => format!("SQLite {}", rusqlite::version()),
            Conn::Postgres(c) => format!("PostgreSQL {}", c.version),
            Conn::MySql(c) => c.version_label(),
            Conn::Mongo(c) => format!("MongoDB {}", c.version),
            Conn::Redis(c) => format!("Redis {}", c.version),
        }
    }
}

pub fn schema(conn: &mut Conn, source: &DataSource) -> Result<Vec<TableInfo>, String> {
    match conn {
        Conn::Sqlite(c) => sqlite::schema(c),
        Conn::Postgres(c) => postgres::schema(c, source),
        Conn::MySql(c) => mysql::schema(c, source),
        Conn::Mongo(c) => mongo::schema(c, source),
        Conn::Redis(c) => redis::schema(c, source),
    }
}

/// Every namespace the server offers, for the schema chooser.
pub fn list_schemas(conn: &mut Conn) -> Result<Vec<String>, String> {
    match conn {
        Conn::Sqlite(_) => Ok(vec!["main".into()]),
        Conn::Postgres(c) => postgres::list_schemas(c),
        Conn::MySql(c) => mysql::list_schemas(c),
        Conn::Mongo(c) => mongo::list_schemas(c),
        Conn::Redis(c) => redis::list_schemas(c),
    }
}

pub fn in_transaction(conn: &mut Conn) -> bool {
    match conn {
        Conn::Sqlite(c) => sqlite::in_transaction(c),
        Conn::Postgres(c) => c.in_tx,
        Conn::MySql(c) => mysql::in_transaction(c),
        Conn::Mongo(_) | Conn::Redis(_) => false,
    }
}

pub fn finish_transaction(conn: &mut Conn, commit: bool) -> Result<(), String> {
    match conn {
        Conn::Sqlite(c) => sqlite::finish_transaction(c, commit),
        Conn::Postgres(c) => postgres::finish_transaction(c, commit),
        Conn::MySql(c) => mysql::finish_transaction(c, commit),
        Conn::Mongo(_) | Conn::Redis(_) => Ok(()),
    }
}

/// Runs a statement or script. With `manual_tx` a transaction is opened first and
/// stays open until [`finish_transaction`].
pub fn run(conn: &mut Conn, sql: &str, limits: Limits, manual_tx: bool) -> Result<Outcome, String> {
    match conn {
        Conn::Sqlite(c) => sqlite::run(c, sql, limits, manual_tx),
        Conn::Postgres(c) => postgres::run(c, sql, limits, manual_tx),
        Conn::MySql(c) => mysql::run(c, sql, limits, manual_tx),
        Conn::Mongo(c) => mongo::run(c, sql, limits),
        Conn::Redis(c) => redis::run(c, sql, limits),
    }
}
