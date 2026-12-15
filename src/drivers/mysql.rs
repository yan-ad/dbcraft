//! Native MySQL / MariaDB driver (pure-Rust client protocol, `mysql` crate).
//!
//! One driver serves both engines: it negotiates `mysql_native_password`,
//! `caching_sha2_password` and MariaDB's `ed25519`/`parsec` plugins, and introspects through
//! `information_schema`, which is identical for MySQL 5.5 → 9.x and MariaDB 10.x → 11.x.
//! Timeouts use `max_execution_time` (MySQL) or `max_statement_time` (MariaDB).
use crate::db::*;
use mysql::{Conn, OptsBuilder, SslOpts, Value, prelude::Queryable};
use std::time::Instant;

pub struct My {
    conn: Conn,
    pub version: String,
    pub maria: bool,
    in_tx: bool,
}

impl My {
    pub fn version_label(&self) -> String {
        format!(
            "{} {}",
            if self.maria { "MariaDB" } else { "MySQL" },
            self.version
        )
    }
}

fn message(error: mysql::Error) -> String {
    match &error {
        mysql::Error::MySqlError(e) if matches!(e.code, 3024 | 1969) => {
            "Query timed out and was cancelled.".into()
        }
        mysql::Error::MySqlError(e) => format!("[{}] {}", e.code, e.message),
        other => other.to_string(),
    }
}

pub fn connect(source: &DataSource) -> Result<My, String> {
    let socket = source.conn_type == ConnType::Socket && !source.socket.trim().is_empty();
    let base = if source.conn_type == ConnType::Url {
        OptsBuilder::from_opts(
            mysql::Opts::from_url(source.url.trim()).map_err(|e| format!("Invalid URL: {e}"))?,
        )
    } else {
        OptsBuilder::new()
    };
    let by_url = source.conn_type == ConnType::Url;
    let mut options = base
        .tcp_connect_timeout(Some(source.connect_timeout()))
        .prefer_socket(false);
    if !by_url {
        options = options
            .ip_or_hostname(Some(if source.host.is_empty() {
                "localhost"
            } else {
                &source.host
            }))
            .tcp_port(if source.port == 0 { 3306 } else { source.port });
    }
    if !by_url || !source.user.is_empty() {
        options = options.user(Some(if source.user.is_empty() {
            "root"
        } else {
            &source.user
        }));
    }
    if source.auth == Auth::Password && !source.password.is_empty() {
        options = options.pass(Some(&source.password));
    }
    if !source.database.is_empty() {
        options = options.db_name(Some(&source.database));
    }
    if socket {
        options = options
            .socket(Some(
                crate::net::expand(&source.socket)
                    .to_string_lossy()
                    .into_owned(),
            ))
            .prefer_socket(true);
    }
    let tls = |source: &DataSource| {
        let mut opts = SslOpts::default()
            .with_danger_accept_invalid_certs(!source.ssl.verifies())
            .with_danger_skip_domain_validation(source.ssl != Ssl::VerifyFull);
        if !source.ca_file.trim().is_empty() {
            opts = opts.with_root_cert_path(Some(crate::net::expand(&source.ca_file)));
        }
        opts
    };
    if source.ssl != Ssl::Disable && !socket {
        options = options.ssl_opts(Some(tls(source)));
    }
    let mut conn = match Conn::new(options.clone()) {
        Ok(conn) => conn,
        // `Prefer`: the server has no TLS, retry in plain text.
        Err(_) if source.ssl == Ssl::Prefer => {
            Conn::new(options.ssl_opts(None::<SslOpts>)).map_err(message)?
        }
        Err(error) => return Err(message(error)),
    };
    let version: String = conn
        .query_first("SELECT VERSION()")
        .map_err(message)?
        .unwrap_or_default();
    let maria = version.to_ascii_lowercase().contains("mariadb");
    // MariaDB prefixes replicas with "5.5.5-"; show the real number.
    let version = version
        .trim_start_matches("5.5.5-")
        .split('-')
        .next()
        .unwrap_or_default()
        .to_owned();
    let charset: String = source
        .prop("character_set")
        .filter(|c| c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_'))
        .unwrap_or("utf8mb4")
        .to_owned();
    let _ = conn.query_drop(format!("SET NAMES {charset}"));
    if let Some(mode) = source.prop("sql_mode") {
        conn.query_drop(format!(
            "SET SESSION sql_mode = '{}'",
            mode.replace('\'', "''")
        ))
        .map_err(message)?;
    }
    Ok(My {
        conn,
        version,
        maria,
        in_tx: false,
    })
}

type Row = Vec<Option<String>>;

fn show(value: &Value) -> Option<String> {
    Some(match value {
        Value::NULL => return None,
        Value::Bytes(bytes) => match std::str::from_utf8(bytes) {
            Ok(text) => text.to_owned(),
            Err(_) => format!("<binary: {} bytes>", bytes.len()),
        },
        Value::Int(v) => v.to_string(),
        Value::UInt(v) => v.to_string(),
        Value::Float(v) => v.to_string(),
        Value::Double(v) => v.to_string(),
        Value::Date(y, mo, d, h, mi, s, us) => {
            let date = format!("{y:04}-{mo:02}-{d:02}");
            if (*h, *mi, *s, *us) == (0, 0, 0, 0) {
                date
            } else if *us == 0 {
                format!("{date} {h:02}:{mi:02}:{s:02}")
            } else {
                format!("{date} {h:02}:{mi:02}:{s:02}.{us:06}")
            }
        }
        Value::Time(neg, days, h, mi, s, us) => {
            let hours = days * 24 + u32::from(*h);
            let sign = if *neg { "-" } else { "" };
            if *us == 0 {
                format!("{sign}{hours:02}:{mi:02}:{s:02}")
            } else {
                format!("{sign}{hours:02}:{mi:02}:{s:02}.{us:06}")
            }
        }
    })
}

fn query(conn: &mut Conn, sql: &str) -> Result<Vec<Row>, String> {
    let rows: Vec<mysql::Row> = conn.query(sql).map_err(message)?;
    Ok(rows
        .iter()
        .map(|row| {
            (0..row.len())
                .map(|i| row.as_ref(i).and_then(show))
                .collect()
        })
        .collect())
}

fn cell(row: &Row, index: usize) -> String {
    row.get(index).cloned().flatten().unwrap_or_default()
}

fn lit(value: &str) -> String {
    format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
}

const SYSTEM: [&str; 4] = ["information_schema", "mysql", "performance_schema", "sys"];

pub fn list_schemas(my: &mut My) -> Result<Vec<String>, String> {
    Ok(query(&mut my.conn, "SHOW DATABASES")?
        .iter()
        .map(|r| cell(r, 0))
        .collect())
}

pub fn schema(my: &mut My, source: &DataSource) -> Result<Vec<TableInfo>, String> {
    let schemas: Vec<String> = if !source.schemas.is_empty() {
        source.schemas.clone()
    } else if !source.database.is_empty() {
        vec![source.database.clone()]
    } else {
        list_schemas(my)?
            .into_iter()
            .filter(|s| !SYSTEM.contains(&s.to_lowercase().as_str()))
            .collect()
    };
    if schemas.is_empty() {
        return Ok(Vec::new());
    }
    let list = schemas.iter().map(|s| lit(s)).collect::<Vec<_>>().join(",");

    let tables = query(
        &mut my.conn,
        &format!(
            "SELECT table_schema, table_name, table_type, table_comment FROM information_schema.tables
             WHERE table_schema IN ({list}) ORDER BY table_schema, table_name"
        ),
    )?;
    let columns = query(
        &mut my.conn,
        &format!(
            "SELECT table_schema, table_name, column_name, column_type, is_nullable, column_default, extra, column_key
             FROM information_schema.columns WHERE table_schema IN ({list})
             ORDER BY table_schema, table_name, ordinal_position"
        ),
    )?;
    let indexes = query(
        &mut my.conn,
        &format!(
            "SELECT table_schema, table_name, index_name, non_unique, column_name
             FROM information_schema.statistics WHERE table_schema IN ({list})
             ORDER BY table_schema, table_name, index_name, seq_in_index"
        ),
    )?;
    let foreign = query(
        &mut my.conn,
        &format!(
            "SELECT table_schema, table_name, constraint_name, column_name,
                    referenced_table_schema, referenced_table_name, referenced_column_name
             FROM information_schema.key_column_usage
             WHERE referenced_table_name IS NOT NULL AND table_schema IN ({list})
             ORDER BY table_schema, table_name, constraint_name, ordinal_position"
        ),
    )?;

    let mut result = Vec::new();
    let mut ddl_budget = 400;
    for table in &tables {
        let (schema_name, name) = (cell(table, 0), cell(table, 1));
        let kind = if cell(table, 2).contains("VIEW") {
            ObjectKind::View
        } else {
            ObjectKind::Table
        };
        let mut info = TableInfo::new(&schema_name, &name, kind, true);
        info.system = SYSTEM.contains(&schema_name.to_lowercase().as_str());
        info.note = cell(table, 3);
        let same = |r: &&Row| cell(r, 0) == schema_name && cell(r, 1) == name;

        for row in columns.iter().filter(same) {
            let nullable = cell(row, 4) == "YES";
            let mut default = row.get(5).cloned().flatten();
            // MariaDB reports a missing default of a nullable column as the text `NULL`.
            if nullable && default.as_deref() == Some("NULL") {
                default = None;
            }
            let extra = cell(row, 6).to_lowercase();
            info.columns.push(ColumnInfo {
                name: cell(row, 2),
                ty: cell(row, 3),
                primary_key: cell(row, 7) == "PRI",
                not_null: !nullable,
                default,
                auto_increment: extra.contains("auto_increment"),
            });
        }

        // Group the per-column rows of `statistics` into indexes.
        let mut grouped: Vec<IndexInfo> = Vec::new();
        for row in indexes.iter().filter(same) {
            let index_name = cell(row, 2);
            let column = cell(row, 4);
            match grouped.iter_mut().find(|i| i.name == index_name) {
                Some(index) => index.columns.push(column),
                None => grouped.push(IndexInfo {
                    primary: index_name == "PRIMARY",
                    unique: cell(row, 3) == "0",
                    name: index_name,
                    columns: vec![column],
                }),
            }
        }
        grouped.sort_by_key(|i| !i.primary);
        info.keys = grouped.iter().filter(|i| i.unique).cloned().collect();
        info.indexes = grouped;

        let mut constraints: Vec<(String, ForeignKeyInfo)> = Vec::new();
        for row in foreign.iter().filter(same) {
            let constraint = cell(row, 2);
            match constraints.iter_mut().find(|(n, _)| *n == constraint) {
                Some((_, fk)) => {
                    fk.columns.push(cell(row, 3));
                    fk.target_columns.push(cell(row, 6));
                }
                None => {
                    let target_schema = cell(row, 4);
                    let target = if target_schema == schema_name {
                        cell(row, 5)
                    } else {
                        format!("{target_schema}.{}", cell(row, 5))
                    };
                    constraints.push((
                        constraint,
                        ForeignKeyInfo {
                            columns: vec![cell(row, 3)],
                            target,
                            target_columns: vec![cell(row, 6)],
                        },
                    ));
                }
            }
        }
        info.foreign_keys = constraints.into_iter().map(|(_, fk)| fk).collect();

        if ddl_budget > 0 && !info.system {
            ddl_budget -= 1;
            let keyword = if kind == ObjectKind::View {
                "VIEW"
            } else {
                "TABLE"
            };
            let sql = format!(
                "SHOW CREATE {keyword} {}",
                Kind::MySql.quote_path(&info.name)
            );
            info.ddl = match query(&mut my.conn, &sql) {
                Ok(rows) => format!("{};", rows.first().map(|r| cell(r, 1)).unwrap_or_default()),
                Err(error) => format!("-- {error}"),
            };
        } else {
            info.ddl =
                "-- DDL is not loaded for this object (too many objects or system schema).".into();
        }
        result.push(info);
    }
    Ok(result)
}

pub fn in_transaction(my: &mut My) -> bool {
    my.in_tx
}

pub fn finish_transaction(my: &mut My, commit: bool) -> Result<(), String> {
    if !my.in_tx {
        return Ok(());
    }
    my.in_tx = false;
    my.conn
        .query_drop(if commit { "COMMIT" } else { "ROLLBACK" })
        .map_err(message)
}

fn track_transaction(my: &mut My, sql: &str) {
    for statement in sql.split(';') {
        let mut words = statement.split_whitespace().map(str::to_ascii_uppercase);
        match (words.next().as_deref(), words.next().as_deref()) {
            (Some("BEGIN"), _) | (Some("START"), Some("TRANSACTION")) => my.in_tx = true,
            (Some("COMMIT"), _) | (Some("ROLLBACK"), None | Some("WORK") | Some("AND")) => {
                my.in_tx = false
            }
            _ => {}
        }
    }
}

pub fn run(my: &mut My, sql: &str, limits: Limits, manual_tx: bool) -> Result<Outcome, String> {
    if sql.trim().is_empty() {
        return Err("Nothing to execute.".into());
    }
    let start = Instant::now();
    let timeout = if my.maria {
        format!("SET SESSION max_statement_time = {}", limits.timeout_secs)
    } else {
        format!(
            "SET SESSION max_execution_time = {}",
            limits.timeout_secs * 1000
        )
    };
    let _ = my.conn.query_drop(timeout);
    if manual_tx && !my.in_tx {
        my.conn.query_drop("START TRANSACTION").map_err(message)?;
        my.in_tx = true;
    }

    let mut result = my.conn.query_iter(sql).map_err(message)?;
    let mut last: Option<QueryResult> = None;
    let mut affected = 0u64;
    let mut statements = 0;
    while let Some(set) = result.iter() {
        statements += 1;
        let columns: Vec<String> = set
            .columns()
            .as_ref()
            .iter()
            .map(|c| c.name_str().into_owned())
            .collect();
        if columns.is_empty() {
            affected += set.affected_rows();
            continue;
        }
        let mut rows = Vec::new();
        let mut truncated = false;
        for row in set {
            let row = row.map_err(message)?;
            if rows.len() == limits.row_limit {
                truncated = true;
                break;
            }
            rows.push(
                (0..row.len())
                    .map(|i| {
                        row.as_ref(i)
                            .and_then(show)
                            .unwrap_or_else(|| "NULL".into())
                    })
                    .collect(),
            );
        }
        last = Some(QueryResult {
            columns,
            rows,
            elapsed: start.elapsed(),
            truncated,
        });
    }
    drop(result);
    track_transaction(my, sql);
    if let Some(rows) = last {
        return Ok(Outcome::Rows(rows));
    }
    let text = match (statements, affected) {
        (1, 0) => "Statement executed successfully".to_owned(),
        (1, 1) => "1 row affected".to_owned(),
        (1, n) => format!("{n} rows affected"),
        _ => "Script executed successfully".to_owned(),
    };
    Ok(Outcome::Done {
        message: text,
        elapsed: start.elapsed(),
    })
}
