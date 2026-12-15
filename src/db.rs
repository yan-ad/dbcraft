use fallible_iterator::FallibleIterator;
use rusqlite::{Connection, OpenFlags, types::ValueRef};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub const MEMORY: &str = ":memory:";
pub const DEFAULT_SQL: &str = "-- Explore your local workspace\nSELECT id, name, email, country, plan\nFROM customers\nORDER BY id;";
pub const ORDERS_SQL: &str = "SELECT o.id, c.name AS customer, o.total, o.status\nFROM orders o\nJOIN customers c ON c.id = o.customer_id\nORDER BY o.total DESC;";

/// A SQLite data source shown in the Database Explorer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DataSource {
    pub id: u64,
    pub name: String,
    /// `None` is the built-in demo database, otherwise a file path or `:memory:`.
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub read_only: bool,
}

impl DataSource {
    pub fn demo() -> Self {
        Self {
            id: 1,
            name: "Demo".into(),
            path: None,
            read_only: false,
        }
    }

    pub fn location(&self) -> String {
        match &self.path {
            None => "built-in demo".into(),
            Some(path) => path.clone(),
        }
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
    /// A single `INTEGER PRIMARY KEY` column is an alias of SQLite's rowid.
    pub auto_increment: bool,
}

#[derive(Clone, Debug)]
pub struct IndexInfo {
    pub name: String,
    pub columns: Vec<String>,
    pub unique: bool,
}

#[derive(Clone, Debug)]
pub struct ForeignKeyInfo {
    pub columns: Vec<String>,
    pub target: String,
    pub target_columns: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct TableInfo {
    pub name: String,
    pub kind: ObjectKind,
    pub system: bool,
    pub columns: Vec<ColumnInfo>,
    /// `PRIMARY` plus unique constraints.
    pub keys: Vec<IndexInfo>,
    /// Every index, including the primary key.
    pub indexes: Vec<IndexInfo>,
    pub foreign_keys: Vec<ForeignKeyInfo>,
    pub ddl: String,
}

pub struct TestReport {
    pub version: String,
    pub elapsed: Duration,
    pub note: Option<&'static str>,
}

fn message(error: rusqlite::Error) -> String {
    match error {
        rusqlite::Error::SqliteFailure(failure, _)
            if failure.code == rusqlite::ErrorCode::OperationInterrupted =>
        {
            "Query timed out and was interrupted.".into()
        }
        other => other.to_string(),
    }
}

/// Expands a leading `~` so users can type `~/data/app.db`.
pub fn expand(path: &str) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(rest),
        None => PathBuf::from(path),
    }
}

pub fn open(source: &DataSource) -> Result<Connection, String> {
    let connection = match &source.path {
        None => {
            let connection = Connection::open_in_memory().map_err(message)?;
            connection
                .execute_batch(include_str!("../assets/demo.sql"))
                .map_err(message)?;
            connection
        }
        Some(path) if path == MEMORY => Connection::open_in_memory().map_err(message)?,
        Some(path) => {
            let flags = if source.read_only {
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX
            } else {
                OpenFlags::default()
            };
            Connection::open_with_flags(expand(path), flags).map_err(message)?
        }
    };
    // Fails early (e.g. "file is not a database") instead of on the first query.
    connection
        .query_row("SELECT count(*) FROM sqlite_master", [], |row| {
            row.get::<_, i64>(0)
        })
        .map_err(message)?;
    Ok(connection)
}

/// Checks a data source without creating files that do not exist yet.
pub fn test(source: &DataSource) -> Result<TestReport, String> {
    let start = Instant::now();
    if let Some(path) = source.path.as_deref().filter(|p| *p != MEMORY) {
        let path = expand(path);
        if path.is_dir() {
            return Err("The path is a folder, not a database file.".into());
        }
        if !path.exists() {
            if source.read_only {
                return Err("The file does not exist.".into());
            }
            if !path
                .parent()
                .is_none_or(|parent| parent.as_os_str().is_empty() || parent.is_dir())
            {
                return Err("The folder for this file does not exist.".into());
            }
            return Ok(TestReport {
                version: rusqlite::version().into(),
                elapsed: start.elapsed(),
                note: Some("The file does not exist yet and will be created."),
            });
        }
    }
    let connection = open(source)?;
    let version = connection
        .query_row("SELECT sqlite_version()", [], |row| row.get(0))
        .map_err(message)?;
    Ok(TestReport {
        version,
        elapsed: start.elapsed(),
        note: None,
    })
}

pub fn schema(connection: &Connection) -> Result<Vec<TableInfo>, String> {
    read_schema(connection).map_err(message)
}

fn read_schema(connection: &Connection) -> rusqlite::Result<Vec<TableInfo>> {
    let mut objects = connection.prepare(
        "SELECT name, type, sql FROM sqlite_master WHERE type IN ('table', 'view') ORDER BY name",
    )?;
    let objects = objects
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    objects
        .into_iter()
        .map(|(name, kind, ddl)| {
            let mut info =
                connection.prepare("SELECT name, type, \"notnull\", dflt_value, pk FROM pragma_table_info(?1)")?;
            let mut columns = info
                .query_map([&name], |row| {
                    Ok(ColumnInfo {
                        name: row.get(0)?,
                        ty: row.get::<_, String>(1)?.to_lowercase(),
                        not_null: row.get::<_, i64>(2)? != 0,
                        default: row.get(3)?,
                        primary_key: row.get::<_, i64>(4)? != 0,
                        auto_increment: false,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let pk: Vec<&ColumnInfo> = columns.iter().filter(|c| c.primary_key).collect();
            let rowid_alias = pk.len() == 1
                && pk[0].ty == "integer"
                && !ddl.as_deref().is_some_and(|sql| sql.to_uppercase().contains("WITHOUT ROWID"));
            if rowid_alias {
                if let Some(column) = columns.iter_mut().find(|c| c.primary_key) {
                    column.auto_increment = true;
                }
            }

            let mut primary: Vec<(i64, String)> = {
                let mut stmt = connection.prepare("SELECT pk, name FROM pragma_table_info(?1) WHERE pk > 0")?;
                stmt.query_map([&name], |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<rusqlite::Result<_>>()?
            };
            primary.sort();
            let primary_columns: Vec<String> = primary.into_iter().map(|(_, n)| n).collect();

            let mut list = connection.prepare("SELECT name, \"unique\", origin FROM pragma_index_list(?1)")?;
            let listed = list
                .query_map([&name], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? != 0, row.get::<_, String>(2)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut keys = Vec::new();
            let mut indexes = Vec::new();
            if !primary_columns.is_empty() {
                let primary = IndexInfo { name: "PRIMARY".into(), columns: primary_columns, unique: true };
                keys.push(primary.clone());
                indexes.push(primary);
            }
            for (index_name, unique, origin) in listed {
                if origin == "pk" {
                    continue;
                }
                let mut cols = connection.prepare("SELECT name FROM pragma_index_info(?1) ORDER BY seqno")?;
                let columns = cols
                    .query_map([&index_name], |row| Ok(row.get::<_, Option<String>>(0)?.unwrap_or_else(|| "<expr>".into())))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                let index = IndexInfo { name: index_name, columns, unique };
                if origin == "u" {
                    keys.push(index.clone());
                }
                indexes.push(index);
            }

            let mut fk = connection.prepare(
                "SELECT id, \"table\", \"from\", \"to\" FROM pragma_foreign_key_list(?1) ORDER BY id, seq",
            )?;
            let rows = fk
                .query_map([&name], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, Option<String>>(3)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut foreign_keys: Vec<(i64, ForeignKeyInfo)> = Vec::new();
            for (id, target, from, to) in rows {
                match foreign_keys.iter_mut().find(|(i, _)| *i == id) {
                    Some((_, key)) => {
                        key.columns.push(from);
                        key.target_columns.extend(to);
                    }
                    None => foreign_keys.push((
                        id,
                        ForeignKeyInfo { columns: vec![from], target, target_columns: to.into_iter().collect() },
                    )),
                }
            }

            Ok(TableInfo {
                system: name.starts_with("sqlite_"),
                kind: if kind == "view" { ObjectKind::View } else { ObjectKind::Table },
                ddl: ddl.map(|sql| format!("{sql};")).unwrap_or_else(|| "-- Internal SQLite table".into()),
                name,
                columns,
                keys,
                indexes,
                foreign_keys: foreign_keys.into_iter().map(|(_, k)| k).collect(),
            })
        })
        .collect()
}

pub fn in_transaction(connection: &Connection) -> bool {
    !connection.is_autocommit()
}

pub fn finish_transaction(connection: &Connection, commit: bool) -> Result<(), String> {
    if connection.is_autocommit() {
        return Ok(());
    }
    connection
        .execute_batch(if commit { "COMMIT" } else { "ROLLBACK" })
        .map_err(message)
}

/// Runs a statement (or a script). With `manual_tx` a transaction is opened first
/// and stays open until [`finish_transaction`].
pub fn run(
    connection: &Connection,
    sql: &str,
    limits: Limits,
    manual_tx: bool,
) -> Result<Outcome, String> {
    if sql.trim().is_empty() {
        return Err("Nothing to execute.".into());
    }
    let start = Instant::now();
    if manual_tx && connection.is_autocommit() {
        connection.execute_batch("BEGIN").map_err(message)?;
    }
    let deadline = start + Duration::from_secs(limits.timeout_secs);
    let _ = connection.progress_handler(1000, Some(move || Instant::now() >= deadline));
    let outcome = execute(connection, sql, start, limits.row_limit);
    let _ = connection.progress_handler(0, None::<fn() -> bool>);
    outcome
}

fn execute(
    connection: &Connection,
    sql: &str,
    start: Instant,
    row_limit: usize,
) -> Result<Outcome, String> {
    let changes_before = connection.total_changes();
    let mut batch = rusqlite::Batch::new(connection, sql);
    let mut count = 0;
    let mut last_rows = None;
    while let Some(mut statement) = batch.next().map_err(message)? {
        count += 1;
        last_rows = None;
        if statement.column_count() == 0 {
            statement.execute([]).map_err(message)?;
        } else {
            last_rows = Some(read_rows(&mut statement, start, row_limit)?);
        }
    }
    if let Some(result) = last_rows {
        return Ok(Outcome::Rows(result));
    }
    let message = match (count, connection.total_changes() - changes_before) {
        (0, _) => return Err("Nothing to execute.".into()),
        (1, 0) => "Statement executed successfully".to_owned(),
        (1, 1) => "1 row affected".to_owned(),
        (1, n) => format!("{n} rows affected"),
        _ => "Script executed successfully".to_owned(),
    };
    Ok(Outcome::Done {
        message,
        elapsed: start.elapsed(),
    })
}

fn read_rows(
    statement: &mut rusqlite::Statement<'_>,
    start: Instant,
    row_limit: usize,
) -> Result<QueryResult, String> {
    let columns = statement
        .column_names()
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let mut cursor = statement.query([]).map_err(message)?;
    let mut rows = Vec::new();
    let mut truncated = false;
    while let Some(row) = cursor.next().map_err(message)? {
        if rows.len() == row_limit {
            truncated = true;
            break;
        }
        let values = (0..columns.len())
            .map(|index| {
                Ok(match row.get_ref(index)? {
                    ValueRef::Null => "NULL".into(),
                    ValueRef::Integer(v) => v.to_string(),
                    ValueRef::Real(v) => v.to_string(),
                    ValueRef::Text(v) => String::from_utf8_lossy(v).into_owned(),
                    ValueRef::Blob(v) => format!("<blob: {} bytes>", v.len()),
                })
            })
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(message)?;
        rows.push(values);
    }
    Ok(QueryResult {
        columns,
        rows,
        elapsed: start.elapsed(),
        truncated,
    })
}

pub fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demo() -> Connection {
        open(&DataSource::demo()).unwrap()
    }

    fn rows(connection: &Connection, sql: &str) -> QueryResult {
        match run(connection, sql, Limits::default(), false).unwrap() {
            Outcome::Rows(result) => result,
            Outcome::Done { .. } => panic!("expected rows"),
        }
    }

    fn temp_db(name: &str) -> String {
        std::env::temp_dir()
            .join(format!("dbcraft-{}-{name}.db", std::process::id()))
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn default_query_and_join_work() {
        let c = demo();
        let customers = rows(&c, DEFAULT_SQL);
        assert_eq!(
            customers.columns,
            ["id", "name", "email", "country", "plan"]
        );
        assert_eq!(customers.rows.len(), 12);
        assert_eq!(rows(&c, ORDERS_SQL).rows.len(), 8);
    }

    #[test]
    fn writes_ddl_and_scripts_are_supported() {
        let c = demo();
        let done = |sql| match run(&c, sql, Limits::default(), false).unwrap() {
            Outcome::Done { message, .. } => message,
            Outcome::Rows(_) => panic!("expected done"),
        };
        assert_eq!(done("DELETE FROM orders WHERE id = 1001"), "1 row affected");
        assert_eq!(
            done("CREATE TABLE t (x)"),
            "Statement executed successfully"
        );
        assert_eq!(
            done("INSERT INTO t VALUES (1); INSERT INTO t VALUES (2);"),
            "Script executed successfully"
        );
        assert_eq!(rows(&c, "SELECT x FROM t").rows.len(), 2);
        assert!(run(&c, "not sql", Limits::default(), false).is_err());
        assert!(run(&c, "   ", Limits::default(), false).is_err());
    }

    #[test]
    fn manual_transactions_commit_and_roll_back() {
        let c = demo();
        let manual = |sql| run(&c, sql, Limits::default(), true).unwrap();
        manual("DELETE FROM orders");
        assert!(in_transaction(&c));
        finish_transaction(&c, false).unwrap();
        assert!(!in_transaction(&c));
        assert_eq!(rows(&c, "SELECT * FROM orders").rows.len(), 8);
        manual("DELETE FROM orders");
        finish_transaction(&c, true).unwrap();
        assert_eq!(rows(&c, "SELECT * FROM orders").rows.len(), 0);
    }

    #[test]
    fn file_sources_persist_and_honor_read_only() {
        let path = temp_db("file");
        let source = DataSource {
            id: 2,
            name: "File".into(),
            path: Some(path.clone()),
            read_only: false,
        };
        let report = test(&source).unwrap();
        assert!(report.note.is_some());
        let c = open(&source).unwrap();
        run(
            &c,
            "CREATE TABLE a (id INTEGER PRIMARY KEY); INSERT INTO a VALUES (7)",
            Limits::default(),
            false,
        )
        .unwrap();
        drop(c);
        assert!(test(&source).unwrap().note.is_none());
        let ro = DataSource {
            read_only: true,
            ..source
        };
        let c = open(&ro).unwrap();
        assert_eq!(rows(&c, "SELECT id FROM a").rows[0], ["7"]);
        assert!(run(&c, "INSERT INTO a VALUES (8)", Limits::default(), false).is_err());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn rejects_non_database_files_and_folders() {
        let path = temp_db("junk");
        std::fs::write(
            &path,
            "this is not a sqlite database, just text padding".repeat(8),
        )
        .unwrap();
        let source = DataSource {
            id: 3,
            name: "Junk".into(),
            path: Some(path.clone()),
            read_only: false,
        };
        assert!(open(&source).is_err());
        assert!(test(&source).is_err());
        let dir = DataSource {
            path: Some(std::env::temp_dir().to_string_lossy().into_owned()),
            ..source
        };
        assert!(test(&dir).is_err());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn schema_lists_tables_views_columns_and_ddl() {
        let c = demo();
        run(
            &c,
            "CREATE VIEW big AS SELECT * FROM orders WHERE total > 100",
            Limits::default(),
            false,
        )
        .unwrap();
        let tables = schema(&c).unwrap();
        let names: Vec<_> = tables.iter().map(|t| (t.name.as_str(), t.kind)).collect();
        assert_eq!(
            names,
            [
                ("big", ObjectKind::View),
                ("customers", ObjectKind::Table),
                ("orders", ObjectKind::Table),
                ("products", ObjectKind::Table)
            ]
        );
        let id = &tables[1].columns[0];
        assert_eq!(
            (id.name.as_str(), id.ty.as_str(), id.primary_key),
            ("id", "integer", true)
        );
        assert!(tables[2].ddl.starts_with("CREATE TABLE orders"));
    }

    #[test]
    fn schema_reads_keys_indexes_defaults_and_foreign_keys() {
        let c = demo();
        run(
            &c,
            "CREATE TABLE t (a INTEGER, b TEXT NOT NULL DEFAULT 'x', c INT, PRIMARY KEY (a, c), UNIQUE (b));
             CREATE INDEX idx_c ON t (c);
             CREATE TABLE child (id INTEGER PRIMARY KEY, a INT, c INT, FOREIGN KEY (a, c) REFERENCES t (a, c))",
            Limits::default(),
            false,
        )
        .unwrap();
        let tables = schema(&c).unwrap();
        let t = tables.iter().find(|t| t.name == "t").unwrap();
        assert_eq!(t.columns[1].default.as_deref(), Some("'x'"));
        assert!(
            !t.columns[0].auto_increment,
            "composite keys are not rowid aliases"
        );
        let key_names: Vec<_> = t
            .keys
            .iter()
            .map(|k| (k.name.as_str(), k.columns.clone()))
            .collect();
        assert_eq!(
            key_names[0],
            ("PRIMARY", vec!["a".to_owned(), "c".to_owned()])
        );
        assert_eq!(t.keys.len(), 2, "PRIMARY and UNIQUE (b)");
        assert!(t.indexes.iter().any(|i| i.name == "idx_c" && !i.unique));
        assert!(t.indexes.iter().any(|i| i.name == "PRIMARY"));
        let child = tables.iter().find(|t| t.name == "child").unwrap();
        assert!(child.columns[0].auto_increment);
        assert_eq!(child.foreign_keys.len(), 1);
        assert_eq!(child.foreign_keys[0].columns, ["a", "c"]);
        assert_eq!(child.foreign_keys[0].target, "t");
    }

    #[test]
    fn preserves_headers_for_empty_results_and_formats_values() {
        let c = demo();
        let result = rows(&c, "SELECT id FROM customers WHERE 0");
        assert_eq!(result.columns, ["id"]);
        assert!(result.rows.is_empty());
        assert_eq!(
            rows(&c, "SELECT NULL, 42, 1.5, x'ABCD'").rows[0],
            ["NULL", "42", "1.5", "<blob: 2 bytes>"]
        );
    }

    #[test]
    fn limits_large_results_and_times_out() {
        let c = demo();
        let big = "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<600) SELECT x FROM n";
        let result = rows(&c, big);
        assert_eq!(result.rows.len(), 500);
        assert!(result.truncated);
        let slow =
            "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n) SELECT count(*) FROM n";
        let limits = Limits {
            row_limit: 10,
            timeout_secs: 1,
        };
        let error = run(&c, slow, limits, false).err().unwrap();
        assert!(error.contains("timed out"), "{error}");
    }

    #[test]
    fn csv_escapes_quotes_commas_and_newlines() {
        let c = demo();
        let result = rows(
            &c,
            "SELECT 'a,b' AS label, 'say \"hi\"' AS note, char(10) AS newline",
        );
        assert_eq!(
            result.csv(),
            "\"label\",\"note\",\"newline\"\r\n\"a,b\",\"say \"\"hi\"\"\",\"\n\""
        );
    }
}
