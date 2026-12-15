//! Native PostgreSQL driver (wire protocol v3 through `postgres`/`tokio-postgres`).
//!
//! Results use the simple-query (text) protocol, so every type — including enums, ranges,
//! arrays, `numeric` and extension types — renders without a per-type decoder. Introspection
//! reads `pg_catalog`, and gates newer columns (`attidentity`, …) on `server_version_num`,
//! so it works across PostgreSQL 9.4 → current.
use crate::db::*;
use postgres::{Client, Config, NoTls, SimpleQueryMessage, config::SslMode, error::SqlState};
use postgres_native_tls::MakeTlsConnector;
use std::time::Instant;

pub struct Pg {
    client: Client,
    pub version: String,
    version_num: i32,
    pub in_tx: bool,
}

/// Full error chain, e.g. "error connecting to server: Connection refused (os error 61)".
fn chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(inner) = source {
        let inner_text = inner.to_string();
        if !text.contains(&inner_text) {
            text.push_str(": ");
            text.push_str(&inner_text);
        }
        source = inner.source();
    }
    text
}

fn message(error: postgres::Error) -> String {
    match error.as_db_error() {
        Some(db) => {
            if db.code() == &SqlState::QUERY_CANCELED && db.message().contains("statement timeout")
            {
                return "Query timed out and was cancelled.".into();
            }
            let mut text = db.message().to_owned();
            if let Some(detail) = db.detail() {
                text.push('\n');
                text.push_str(detail);
            }
            if let Some(hint) = db.hint() {
                text.push_str("\nHint: ");
                text.push_str(hint);
            }
            text
        }
        None => chain(&error),
    }
}

pub fn connect(source: &DataSource) -> Result<Pg, String> {
    let from_url = source.conn_type == ConnType::Url;
    let socket = source.conn_type == ConnType::Socket && !source.socket.trim().is_empty();
    let mut config: Config = if from_url {
        source
            .url
            .trim()
            .parse()
            .map_err(|e: postgres::Error| format!("Invalid URL: {e}"))?
    } else {
        Config::new()
    };
    if !from_url {
        if socket {
            config.host_path(crate::net::expand(&source.socket));
        } else {
            config.host(if source.host.is_empty() {
                "localhost"
            } else {
                &source.host
            });
        }
        config.port(if source.port == 0 { 5432 } else { source.port });
    }
    config.connect_timeout(source.connect_timeout());
    config.application_name(source.prop("application_name").unwrap_or("dbcraft"));
    if !source.user.is_empty() || !from_url {
        config.user(if source.user.is_empty() {
            "postgres"
        } else {
            &source.user
        });
    }
    if let Some(options) = source.prop("options") {
        config.options(options);
    }
    if source.auth == Auth::Password && !source.password.is_empty() {
        config.password(&source.password);
    }
    if !source.database.is_empty() {
        config.dbname(&source.database);
    }
    let plain = source.ssl == Ssl::Disable
        || socket
        || config
            .get_hosts()
            .iter()
            .all(|h| matches!(h, postgres::config::Host::Unix(_)));
    config.ssl_mode(match source.ssl {
        _ if plain => SslMode::Disable,
        Ssl::Disable => SslMode::Disable,
        Ssl::Prefer => SslMode::Prefer,
        _ => SslMode::Require,
    });
    let client = if plain {
        config.connect(NoTls)
    } else {
        config.connect(MakeTlsConnector::new(crate::net::tls_connector(source)?))
    }
    .map_err(message)?;

    let mut pg = Pg {
        client,
        version: String::new(),
        version_num: 0,
        in_tx: false,
    };
    let rows = query(
        &mut pg.client,
        "SELECT current_setting('server_version'), current_setting('server_version_num')",
    )?;
    let row = rows.first().ok_or("The server returned no version.")?;
    pg.version = cell(row, 0)
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_owned();
    pg.version_num = cell(row, 1).parse().unwrap_or(0);
    Ok(pg)
}

type Row = Vec<Option<String>>;

fn cell(row: &Row, index: usize) -> String {
    row.get(index).cloned().flatten().unwrap_or_default()
}

fn lit(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn query(client: &mut Client, sql: &str) -> Result<Vec<Row>, String> {
    let messages = client.simple_query(sql).map_err(message)?;
    Ok(messages
        .into_iter()
        .filter_map(|m| match m {
            SimpleQueryMessage::Row(row) => Some(
                (0..row.len())
                    .map(|i| row.get(i).map(str::to_owned))
                    .collect(),
            ),
            _ => None,
        })
        .collect())
}

pub fn list_schemas(pg: &mut Pg) -> Result<Vec<String>, String> {
    let rows = query(
        &mut pg.client,
        "SELECT nspname FROM pg_namespace WHERE nspname NOT LIKE 'pg\\_toast%' AND nspname NOT LIKE 'pg\\_temp%' ORDER BY nspname",
    )?;
    Ok(rows.iter().map(|r| cell(r, 0)).collect())
}

fn is_system_schema(name: &str) -> bool {
    name == "information_schema" || name.starts_with("pg_")
}

pub fn schema(pg: &mut Pg, source: &DataSource) -> Result<Vec<TableInfo>, String> {
    let schemas: Vec<String> = if source.schemas.is_empty() {
        let current = query(&mut pg.client, "SELECT current_schema()")?;
        vec![
            current
                .first()
                .map(|r| cell(r, 0))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "public".into()),
        ]
    } else {
        source.schemas.clone()
    };
    let schema_list = schemas.iter().map(|s| lit(s)).collect::<Vec<_>>().join(",");

    let tables = query(
        &mut pg.client,
        &format!(
            "SELECT c.oid::bigint, n.nspname, c.relname, c.relkind::text,
                    CASE WHEN c.relkind IN ('v','m') THEN pg_get_viewdef(c.oid, true) END
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
             WHERE n.nspname IN ({schema_list}) AND c.relkind IN ('r','p','f','v','m')
             ORDER BY n.nspname, c.relname"
        ),
    )?;
    if tables.is_empty() {
        return Ok(Vec::new());
    }
    let oids = tables
        .iter()
        .map(|r| cell(r, 0))
        .collect::<Vec<_>>()
        .join(",");

    let identity = if pg.version_num >= 100_000 {
        "a.attidentity::text"
    } else {
        "''::text"
    };
    let generated = if pg.version_num >= 120_000 {
        "a.attgenerated::text"
    } else {
        "''::text"
    };
    let columns = query(
        &mut pg.client,
        &format!(
            "SELECT a.attrelid::bigint, a.attname, format_type(a.atttypid, a.atttypmod), a.attnotnull,
                    pg_get_expr(d.adbin, d.adrelid), {identity}, {generated}
             FROM pg_attribute a
             LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum
             WHERE a.attrelid IN ({oids}) AND a.attnum > 0 AND NOT a.attisdropped
             ORDER BY a.attrelid, a.attnum"
        ),
    )?;
    let constraints = query(
        &mut pg.client,
        &format!(
            "SELECT c.conrelid::bigint, c.conname, c.contype::text,
                    array_to_string(ARRAY(SELECT a.attname FROM unnest(c.conkey) WITH ORDINALITY k(n, o)
                        JOIN pg_attribute a ON a.attrelid = c.conrelid AND a.attnum = k.n ORDER BY k.o), ','),
                    c.confrelid::regclass::text,
                    array_to_string(ARRAY(SELECT a.attname FROM unnest(c.confkey) WITH ORDINALITY k(n, o)
                        JOIN pg_attribute a ON a.attrelid = c.confrelid AND a.attnum = k.n ORDER BY k.o), ','),
                    pg_get_constraintdef(c.oid, true)
             FROM pg_constraint c
             WHERE c.conrelid IN ({oids}) AND c.contype IN ('p','u','f','c')
             ORDER BY c.conrelid, (c.contype = 'p') DESC, c.conname"
        ),
    )?;
    let indexes = query(
        &mut pg.client,
        &format!(
            "SELECT i.indrelid::bigint, ic.relname, i.indisunique, i.indisprimary,
                    array_to_string(ARRAY(SELECT a.attname
                        FROM unnest(string_to_array(i.indkey::text, ' ')) WITH ORDINALITY u(k, o)
                        JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = u.k::int2
                        ORDER BY u.o), ','),
                    pg_get_indexdef(i.indexrelid),
                    EXISTS (SELECT 1 FROM pg_constraint x WHERE x.conindid = i.indexrelid)
             FROM pg_index i JOIN pg_class ic ON ic.oid = i.indexrelid
             WHERE i.indrelid IN ({oids})
             ORDER BY i.indrelid, ic.relname"
        ),
    )?;

    let split = |text: String| -> Vec<String> {
        text.split(',')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let flag = |row: &Row, index: usize| cell(row, index) == "t";

    let mut result = Vec::new();
    for table in &tables {
        let oid = cell(table, 0);
        let schema_name = cell(table, 1);
        let relname = cell(table, 2);
        let relkind = cell(table, 3);
        let kind = if matches!(relkind.as_str(), "v" | "m") {
            ObjectKind::View
        } else {
            ObjectKind::Table
        };
        let mut info = TableInfo::new(&schema_name, &relname, kind, true);
        info.system = is_system_schema(&schema_name);
        if relkind == "m" {
            info.note = "materialized view".into();
        } else if relkind == "f" {
            info.note = "foreign table".into();
        }

        let mut defs = Vec::new();
        for row in columns.iter().filter(|r| cell(r, 0) == oid) {
            let default = Some(cell(row, 4)).filter(|d| !d.is_empty());
            let identity = cell(row, 5);
            let generated = !cell(row, 6).is_empty();
            let serial = default
                .as_deref()
                .is_some_and(|d| d.starts_with("nextval("));
            let name = cell(row, 1);
            let ty = cell(row, 2);
            let not_null = flag(row, 3);
            let mut line = format!("    {} {}", Kind::Postgres.quote(&name), ty);
            match identity.as_str() {
                "a" => line.push_str(" GENERATED ALWAYS AS IDENTITY"),
                "d" => line.push_str(" GENERATED BY DEFAULT AS IDENTITY"),
                _ => {}
            }
            if let (Some(d), false) = (&default, !identity.is_empty() || generated) {
                line.push_str(&format!(" DEFAULT {d}"));
            } else if let (Some(d), true) = (&default, generated) {
                line.push_str(&format!(" GENERATED ALWAYS AS ({d}) STORED"));
            }
            if not_null {
                line.push_str(" NOT NULL");
            }
            defs.push(line);
            info.columns.push(ColumnInfo {
                name,
                ty,
                primary_key: false,
                not_null,
                default: if identity.is_empty() { default } else { None },
                auto_increment: serial || !identity.is_empty(),
            });
        }

        for row in constraints.iter().filter(|r| cell(r, 0) == oid) {
            let name = cell(row, 1);
            let columns_of = split(cell(row, 3));
            match cell(row, 2).as_str() {
                "p" => {
                    for column in &mut info.columns {
                        if columns_of.contains(&column.name) {
                            column.primary_key = true;
                        }
                    }
                    info.keys.push(IndexInfo {
                        name: name.clone(),
                        columns: columns_of,
                        unique: true,
                        primary: true,
                    });
                }
                "u" => info.keys.push(IndexInfo {
                    name: name.clone(),
                    columns: columns_of,
                    unique: true,
                    primary: false,
                }),
                "f" => info.foreign_keys.push(ForeignKeyInfo {
                    columns: columns_of,
                    target: cell(row, 4),
                    target_columns: split(cell(row, 5)),
                }),
                _ => {}
            }
            defs.push(format!(
                "    CONSTRAINT {} {}",
                Kind::Postgres.quote(&name),
                cell(row, 6)
            ));
        }

        let mut extra_indexes = Vec::new();
        for row in indexes.iter().filter(|r| cell(r, 0) == oid) {
            info.indexes.push(IndexInfo {
                name: cell(row, 1),
                columns: split(cell(row, 4)),
                unique: flag(row, 2),
                primary: flag(row, 3),
            });
            if !flag(row, 6) {
                extra_indexes.push(format!("{};", cell(row, 5)));
            }
        }

        info.ddl = if kind == ObjectKind::View {
            let keyword = if relkind == "m" {
                "MATERIALIZED VIEW"
            } else {
                "VIEW"
            };
            format!(
                "CREATE {keyword} {}.{} AS\n{}",
                Kind::Postgres.quote(&schema_name),
                Kind::Postgres.quote(&relname),
                cell(table, 4).trim_end_matches(';').to_owned() + ";"
            )
        } else {
            let mut ddl = format!(
                "CREATE TABLE {}.{} (\n{}\n);",
                Kind::Postgres.quote(&schema_name),
                Kind::Postgres.quote(&relname),
                defs.join(",\n")
            );
            for index in extra_indexes {
                ddl.push_str("\n\n");
                ddl.push_str(&index);
            }
            ddl
        };
        result.push(info);
    }
    Ok(result)
}

pub fn finish_transaction(pg: &mut Pg, commit: bool) -> Result<(), String> {
    if !pg.in_tx {
        return Ok(());
    }
    let outcome = query(&mut pg.client, if commit { "COMMIT" } else { "ROLLBACK" });
    pg.in_tx = false;
    outcome.map(|_| ())
}

/// Tracks `BEGIN` / `COMMIT` / `ROLLBACK` typed by the user, since the protocol status byte
/// is not exposed by the client.
fn track_transaction(pg: &mut Pg, sql: &str) {
    for statement in sql.split(';') {
        let mut words = statement.split_whitespace().map(str::to_ascii_uppercase);
        match (words.next().as_deref(), words.next().as_deref()) {
            (Some("BEGIN" | "START"), _) => pg.in_tx = true,
            (Some("COMMIT" | "END"), _) => pg.in_tx = false,
            (Some("ROLLBACK" | "ABORT"), second) if second != Some("TO") => pg.in_tx = false,
            _ => {}
        }
    }
}

fn is_select_like(sql: &str) -> bool {
    let trimmed = sql.trim().trim_end_matches(';').trim();
    if trimmed.contains(';') {
        return false;
    }
    let first = trimmed
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    matches!(first.as_str(), "SELECT" | "WITH" | "TABLE" | "VALUES")
}

pub fn run(pg: &mut Pg, sql: &str, limits: Limits, manual_tx: bool) -> Result<Outcome, String> {
    if sql.trim().is_empty() {
        return Err("Nothing to execute.".into());
    }
    let start = Instant::now();
    let _ = pg.client.simple_query(&format!(
        "SET statement_timeout = {}",
        limits.timeout_secs * 1000
    ));
    if manual_tx && !pg.in_tx {
        query(&mut pg.client, "BEGIN")?;
        pg.in_tx = true;
    }

    // A server-side cursor streams only `row_limit + 1` rows of a big SELECT.
    if !pg.in_tx && is_select_like(sql) {
        let body = sql.trim().trim_end_matches(';');
        let attempt = (|| -> Result<Vec<SimpleQueryMessage>, postgres::Error> {
            pg.client.simple_query("BEGIN")?;
            let declared = pg.client.simple_query(&format!(
                "DECLARE dbcraft_cursor NO SCROLL CURSOR WITHOUT HOLD FOR {body}"
            ));
            if let Err(error) = declared {
                let _ = pg.client.simple_query("ROLLBACK");
                return Err(error);
            }
            let fetched = pg.client.simple_query(&format!(
                "FETCH FORWARD {} FROM dbcraft_cursor",
                limits.row_limit + 1
            ));
            let _ = pg.client.simple_query("ROLLBACK");
            fetched
        })();
        match attempt {
            Ok(messages) => return Ok(collect(messages, start, limits.row_limit, true)),
            // Not cursor-able (data-modifying CTE, …): run it normally below.
            Err(error)
                if error.as_db_error().is_some_and(|d| {
                    d.code() == &SqlState::FEATURE_NOT_SUPPORTED
                        || d.code() == &SqlState::SYNTAX_ERROR
                        || d.code() == &SqlState::INVALID_CURSOR_DEFINITION
                }) => {}
            Err(error) => return Err(message(error)),
        }
    }

    let result = pg.client.simple_query(sql);
    track_transaction(pg, sql);
    let messages = result.map_err(message)?;
    Ok(collect(messages, start, limits.row_limit, false))
}

/// Folds the message stream of a (multi-statement) script into a single outcome.
fn collect(
    messages: Vec<SimpleQueryMessage>,
    start: Instant,
    row_limit: usize,
    from_cursor: bool,
) -> Outcome {
    let mut columns: Vec<String> = Vec::new();
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut have_rows = false;
    let mut affected = 0u64;
    let mut statements = 0;
    for item in messages {
        match item {
            SimpleQueryMessage::RowDescription(description) => {
                // A new result set replaces the previous one; only the last one is shown.
                columns = description.iter().map(|c| c.name().to_owned()).collect();
                rows.clear();
                have_rows = true;
            }
            SimpleQueryMessage::Row(row) => {
                if !have_rows || columns.is_empty() {
                    columns = row.columns().iter().map(|c| c.name().to_owned()).collect();
                    have_rows = true;
                }
                rows.push(
                    (0..row.len())
                        .map(|i| row.get(i).map_or_else(|| "NULL".into(), str::to_owned))
                        .collect(),
                );
            }
            SimpleQueryMessage::CommandComplete(count) => {
                statements += 1;
                if !have_rows {
                    affected += count;
                }
            }
            _ => {}
        }
    }
    let _ = from_cursor;
    if have_rows {
        let truncated = rows.len() > row_limit;
        rows.truncate(row_limit);
        return Outcome::Rows(QueryResult {
            columns,
            rows,
            elapsed: start.elapsed(),
            truncated,
        });
    }
    let text = match (statements, affected) {
        (1, 0) => "Statement executed successfully".to_owned(),
        (1, 1) => "1 row affected".to_owned(),
        (1, n) => format!("{n} rows affected"),
        _ => "Script executed successfully".to_owned(),
    };
    Outcome::Done {
        message: text,
        elapsed: start.elapsed(),
    }
}
