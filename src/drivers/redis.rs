//! Native Redis driver (RESP2/RESP3 through the `redis` crate; also works with Valkey/KeyDB).
//!
//! The console takes raw commands, one per line (`GET user:1`, `SCAN 0 MATCH a:* COUNT 50`),
//! plus `BROWSE <key>` which renders any key — string, hash, list, set, sorted set or
//! stream — as a table. Introspection uses `INFO keyspace` and incremental `SCAN`, never `KEYS *`.
use crate::db::*;
use redis::{Connection, Value};
use std::time::{Duration, Instant};

pub struct Redis {
    conn: Connection,
    pub version: String,
    home_db: i64,
}

fn message(error: redis::RedisError) -> String {
    if error.is_timeout() {
        return "Command timed out.".into();
    }
    // Server replies carry a code ("ERR", "WRONGTYPE", …) plus a human readable detail.
    match (error.code(), error.detail()) {
        (Some(code), Some(detail)) => format!("{code} {detail}"),
        (Some(code), None) => code.to_owned(),
        _ => error.to_string(),
    }
}

fn encode(part: &str) -> String {
    part.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn url_for(source: &DataSource) -> String {
    if !source.url.trim().is_empty() {
        return source.url.trim().to_owned();
    }
    let scheme = if !matches!(source.ssl, Ssl::Disable | Ssl::Prefer) {
        "rediss"
    } else {
        "redis"
    };
    let (user, password) = if source.auth == Auth::None {
        ("", "")
    } else {
        (source.user.as_str(), source.password.as_str())
    };
    let auth = match (user.is_empty(), password.is_empty()) {
        (true, true) => String::new(),
        (true, false) => format!(":{}@", encode(password)),
        (false, _) => format!("{}:{}@", encode(user), encode(password)),
    };
    let host = if source.host.is_empty() {
        "localhost"
    } else {
        &source.host
    };
    let port = if source.port == 0 { 6379 } else { source.port };
    let db = source.database.trim().trim_start_matches("db");
    let db = if db.is_empty() { "0" } else { db };
    let insecure = if matches!(source.ssl, Ssl::Prefer | Ssl::Require) && scheme == "rediss" {
        "#insecure"
    } else {
        ""
    };
    format!("{scheme}://{auth}{host}:{port}/{db}{insecure}")
}

pub fn connect(source: &DataSource) -> Result<Redis, String> {
    let url = url_for(source);
    let custom_tls = url.starts_with("rediss://")
        && (!source.ca_file.trim().is_empty() || !source.client_cert.trim().is_empty());
    let client = if custom_tls {
        let root_cert = if source.ca_file.trim().is_empty() {
            None
        } else {
            Some(
                std::fs::read(crate::net::expand(&source.ca_file))
                    .map_err(|e| format!("Cannot read the CA file: {e}"))?,
            )
        };
        let client_tls =
            crate::net::client_identity(source)?.map(|(cert, key)| redis::ClientTlsConfig {
                client_cert: cert,
                client_key: key,
            });
        redis::Client::build_with_tls(
            url.as_str(),
            redis::TlsCertificates {
                client_tls,
                root_cert,
            },
        )
        .map_err(message)?
    } else {
        redis::Client::open(url.as_str()).map_err(message)?
    };
    let mut conn = client
        .get_connection_with_timeout(source.connect_timeout())
        .map_err(message)?;
    if let Some(name) = source.prop("client_name") {
        let _: Result<(), _> = redis::cmd("CLIENT")
            .arg("SETNAME")
            .arg(name)
            .query(&mut conn);
    }
    let _ = conn.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = conn.set_write_timeout(Some(Duration::from_secs(15)));
    let info: String = redis::cmd("INFO")
        .arg("server")
        .query(&mut conn)
        .map_err(message)?;
    let field = |name: &str| {
        info.lines()
            .find_map(|l| l.strip_prefix(name))
            .map(|v| v.trim().to_owned())
    };
    let version = field("redis_version:")
        .or_else(|| field("valkey_version:"))
        .unwrap_or_else(|| "unknown".into());
    let home_db = source
        .database
        .trim()
        .trim_start_matches("db")
        .parse()
        .unwrap_or(0);
    Ok(Redis {
        conn,
        version,
        home_db,
    })
}

fn command<T: redis::FromRedisValue>(redis: &mut Redis, args: &[&str]) -> Result<T, String> {
    let mut cmd = redis::cmd(args[0]);
    for arg in &args[1..] {
        cmd.arg(*arg);
    }
    cmd.query(&mut redis.conn).map_err(message)
}

pub fn list_schemas(redis: &mut Redis) -> Result<Vec<String>, String> {
    let count = command::<Vec<String>>(redis, &["CONFIG", "GET", "databases"])
        .ok()
        .and_then(|v| v.get(1).and_then(|n| n.parse::<usize>().ok()))
        .unwrap_or(16);
    Ok((0..count).map(|i| format!("db{i}")).collect())
}

const MAX_KEYS: usize = 2000;

pub fn schema(redis: &mut Redis, source: &DataSource) -> Result<Vec<TableInfo>, String> {
    let dbs: Vec<i64> = if !source.schemas.is_empty() {
        source
            .schemas
            .iter()
            .filter_map(|s| s.trim_start_matches("db").parse().ok())
            .collect()
    } else {
        let info: String = command(redis, &["INFO", "keyspace"])?;
        let mut dbs: Vec<i64> = info
            .lines()
            .filter_map(|l| l.strip_prefix("db")?.split_once(':')?.0.parse().ok())
            .collect();
        if !dbs.contains(&redis.home_db) {
            dbs.push(redis.home_db);
        }
        dbs.sort_unstable();
        dbs
    };

    let mut result = Vec::new();
    for db in dbs {
        let schema = format!("db{db}");
        command::<()>(redis, &["SELECT", &db.to_string()])?;
        let mut keys: Vec<String> = Vec::new();
        let mut cursor = "0".to_owned();
        loop {
            let (next, batch): (String, Vec<String>) =
                command(redis, &["SCAN", &cursor, "COUNT", "500"])?;
            keys.extend(batch);
            cursor = next;
            if cursor == "0" || keys.len() >= MAX_KEYS {
                break;
            }
        }
        keys.sort();
        keys.dedup();
        keys.truncate(MAX_KEYS);
        let mut pipe = redis::pipe();
        for key in &keys {
            pipe.cmd("TYPE").arg(key).cmd("PTTL").arg(key);
        }
        let meta: Vec<redis::Value> = if keys.is_empty() {
            Vec::new()
        } else {
            pipe.query(&mut redis.conn).map_err(message)?
        };
        for (index, key) in keys.iter().enumerate() {
            let ty = match meta.get(index * 2) {
                Some(Value::SimpleString(s)) => s.clone(),
                Some(Value::BulkString(b)) => String::from_utf8_lossy(b).into_owned(),
                _ => "unknown".into(),
            };
            let ttl = match meta.get(index * 2 + 1) {
                Some(Value::Int(ms)) if *ms >= 0 => format!("TTL {} s", ms / 1000),
                Some(Value::Int(-1)) => "no expiry".to_owned(),
                _ => String::new(),
            };
            let mut info = TableInfo::new(&schema, key, ObjectKind::Table, true);
            let columns: &[&str] = match ty.as_str() {
                "hash" => &["field", "value"],
                "list" => &["index", "value"],
                "set" => &["member"],
                "zset" => &["member", "score"],
                "stream" => &["id", "fields"],
                _ => &["value"],
            };
            info.columns = columns
                .iter()
                .map(|c| ColumnInfo {
                    name: (*c).into(),
                    ty: ty.clone(),
                    primary_key: false,
                    not_null: false,
                    default: None,
                    auto_increment: false,
                })
                .collect();
            info.note = ty.clone();
            info.ddl = format!("TYPE {ty}\n{}", ttl);
            result.push(info);
        }
    }
    command::<()>(redis, &["SELECT", &redis.home_db.to_string()])?;
    Ok(result)
}

/// Shell-like tokenizer: `SET "a b" 'c d'`.
fn split_args(line: &str) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '\\') => match chars.next() {
                Some('n') => current.push('\n'),
                Some('t') => current.push('\t'),
                Some('r') => current.push('\r'),
                Some(other) => current.push(other),
                None => return Err("Unterminated string.".into()),
            },
            (Some(_), c) => current.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                started = true;
            }
            (None, c) if c.is_whitespace() => {
                if started || !current.is_empty() {
                    args.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            (None, c) => {
                current.push(c);
                started = true;
            }
        }
    }
    if quote.is_some() {
        return Err("Unterminated string.".into());
    }
    if started || !current.is_empty() {
        args.push(current);
    }
    Ok(args)
}

fn text(value: &Value) -> String {
    match value {
        Value::Nil => "(nil)".into(),
        Value::Int(i) => i.to_string(),
        Value::BulkString(bytes) => match std::str::from_utf8(bytes) {
            Ok(s) => s.to_owned(),
            Err(_) => format!("<binary: {} bytes>", bytes.len()),
        },
        Value::SimpleString(s) => s.clone(),
        Value::Okay => "OK".into(),
        Value::Double(d) => d.to_string(),
        Value::Boolean(b) => b.to_string(),
        Value::VerbatimString { text, .. } => text.clone(),
        Value::Array(items) | Value::Set(items) => format!(
            "[{}]",
            items.iter().map(text).collect::<Vec<_>>().join(", ")
        ),
        Value::Map(pairs) => format!(
            "{{{}}}",
            pairs
                .iter()
                .map(|(k, v)| format!("{}: {}", text(k), text(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        other => format!("{other:?}"),
    }
}

fn table(columns: &[&str], rows: Vec<Vec<String>>, start: Instant, limit: usize) -> Outcome {
    let truncated = rows.len() > limit;
    let rows = rows.into_iter().take(limit).collect();
    Outcome::Rows(QueryResult {
        columns: columns.iter().map(|c| (*c).into()).collect(),
        rows,
        elapsed: start.elapsed(),
        truncated,
    })
}

fn pairs(items: &[Value]) -> Vec<Vec<String>> {
    items
        .chunks(2)
        .map(|c| vec![text(&c[0]), c.get(1).map(text).unwrap_or_default()])
        .collect()
}

fn render(name: &str, args: &[String], value: Value, start: Instant, limit: usize) -> Outcome {
    let upper_args: Vec<String> = args.iter().map(|a| a.to_ascii_uppercase()).collect();
    match value {
        Value::Nil => table(&["value"], vec![vec!["(nil)".into()]], start, limit),
        Value::Okay => Outcome::Done {
            message: "OK".into(),
            elapsed: start.elapsed(),
        },
        Value::SimpleString(s) if s == "OK" => Outcome::Done {
            message: "OK".into(),
            elapsed: start.elapsed(),
        },
        Value::Map(map) => {
            let rows = map.iter().map(|(k, v)| vec![text(k), text(v)]).collect();
            table(&["field", "value"], rows, start, limit)
        }
        Value::Array(items) | Value::Set(items) => {
            let scan = matches!(name, "SCAN" | "SSCAN" | "HSCAN" | "ZSCAN");
            if scan && items.len() == 2 {
                let cursor = text(&items[0]);
                let Value::Array(found) = &items[1] else {
                    return table(&["value"], vec![], start, limit);
                };
                let mut rows: Vec<Vec<String>> = if matches!(name, "HSCAN" | "ZSCAN") {
                    pairs(found)
                } else {
                    found.iter().map(|v| vec![text(v)]).collect()
                };
                let columns: &[&str] = match name {
                    "HSCAN" => &["field", "value"],
                    "ZSCAN" => &["member", "score"],
                    _ => &["value"],
                };
                if cursor != "0" {
                    let mut note = vec![format!("… next cursor: {cursor}")];
                    note.resize(columns.len(), String::new());
                    rows.push(note);
                }
                return table(columns, rows, start, limit);
            }
            if matches!(name, "HGETALL" | "XINFO")
                || (name == "CONFIG" && upper_args.first().is_some_and(|a| a == "GET"))
            {
                return table(&["field", "value"], pairs(&items), start, limit);
            }
            if upper_args.iter().any(|a| a == "WITHSCORES") && items.len() % 2 == 0 {
                return table(&["member", "score"], pairs(&items), start, limit);
            }
            let rows = items
                .iter()
                .enumerate()
                .map(|(i, v)| vec![i.to_string(), text(v)])
                .collect();
            table(&["#", "value"], rows, start, limit)
        }
        Value::BulkString(_) | Value::VerbatimString { .. } => {
            let body = text(&value);
            if body.contains('\n') {
                let lines: Vec<&str> = body.lines().filter(|l| !l.trim().is_empty()).collect();
                let kv = lines
                    .iter()
                    .filter(|l| !l.starts_with('#'))
                    .all(|l| l.contains(':'));
                if kv {
                    let rows = lines
                        .iter()
                        .filter(|l| !l.starts_with('#'))
                        .map(|l| {
                            let (k, v) = l.split_once(':').unwrap_or((l, ""));
                            vec![k.to_owned(), v.trim_end().to_owned()]
                        })
                        .collect();
                    return table(&["field", "value"], rows, start, limit);
                }
                return table(
                    &["value"],
                    lines.iter().map(|l| vec![(*l).to_owned()]).collect(),
                    start,
                    limit,
                );
            }
            table(&["value"], vec![vec![body]], start, limit)
        }
        other => table(&["value"], vec![vec![text(&other)]], start, limit),
    }
}

fn browse(redis: &mut Redis, key: &str, start: Instant, limit: usize) -> Result<Outcome, String> {
    let ty: String = command(redis, &["TYPE", key])?;
    let count = (limit + 1).to_string();
    let last = (limit).to_string();
    Ok(match ty.as_str() {
        "none" => return Err(format!("Key \"{key}\" does not exist.")),
        "string" => {
            let value: Value = command(redis, &["GET", key])?;
            table(&["value"], vec![vec![text(&value)]], start, limit)
        }
        "hash" => {
            let mut rows = Vec::new();
            let mut cursor = "0".to_owned();
            loop {
                let (next, batch): (String, Vec<Value>) =
                    command(redis, &["HSCAN", key, &cursor, "COUNT", "500"])?;
                rows.extend(pairs(&batch));
                cursor = next;
                if cursor == "0" || rows.len() > limit {
                    break;
                }
            }
            table(&["field", "value"], rows, start, limit)
        }
        "list" => {
            let items: Vec<Value> = command(redis, &["LRANGE", key, "0", &last])?;
            let rows = items
                .iter()
                .enumerate()
                .map(|(i, v)| vec![i.to_string(), text(v)])
                .collect();
            table(&["index", "value"], rows, start, limit)
        }
        "set" => {
            let mut rows = Vec::new();
            let mut cursor = "0".to_owned();
            loop {
                let (next, batch): (String, Vec<Value>) =
                    command(redis, &["SSCAN", key, &cursor, "COUNT", "500"])?;
                rows.extend(batch.iter().map(|v| vec![text(v)]));
                cursor = next;
                if cursor == "0" || rows.len() > limit {
                    break;
                }
            }
            table(&["member"], rows, start, limit)
        }
        "zset" => {
            let items: Vec<Value> = command(redis, &["ZRANGE", key, "0", &last, "WITHSCORES"])?;
            table(&["member", "score"], pairs(&items), start, limit)
        }
        "stream" => {
            let entries: Vec<Value> = command(redis, &["XRANGE", key, "-", "+", "COUNT", &count])?;
            let rows = entries
                .iter()
                .map(|entry| match entry {
                    Value::Array(parts) if parts.len() == 2 => {
                        vec![text(&parts[0]), text(&parts[1])]
                    }
                    other => vec![text(other), String::new()],
                })
                .collect();
            table(&["id", "fields"], rows, start, limit)
        }
        other => {
            return Err(format!(
                "BROWSE does not support the \"{other}\" type yet; use a command such as `TYPE {key}`."
            ));
        }
    })
}

pub fn run(redis: &mut Redis, script: &str, limits: Limits) -> Result<Outcome, String> {
    let start = Instant::now();
    let _ = redis
        .conn
        .set_read_timeout(Some(Duration::from_secs(limits.timeout_secs.max(1))));
    let mut last = None;
    for line in script
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with("//"))
    {
        let args = split_args(line)?;
        let Some(name) = args.first().map(|a| a.to_ascii_uppercase()) else {
            continue;
        };
        let outcome = if name == "BROWSE" {
            let key = args.get(1).ok_or("Usage: BROWSE <key>")?;
            browse(redis, key, start, limits.row_limit)?
        } else {
            let mut cmd = redis::cmd(&name);
            for arg in &args[1..] {
                cmd.arg(arg.as_str());
            }
            let value: Value = cmd.query(&mut redis.conn).map_err(message)?;
            if let (true, Some(Ok(index))) =
                (name == "SELECT", args.get(1).map(|a| a.parse::<i64>()))
            {
                redis.home_db = index;
            }
            render(&name, &args[1..], value, start, limits.row_limit)
        };
        last = Some(outcome);
    }
    last.ok_or_else(|| "Nothing to execute.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_quoted_arguments() {
        assert_eq!(
            split_args(r#"SET "a b" 'c d' e"#).unwrap(),
            ["SET", "a b", "c d", "e"]
        );
        assert_eq!(split_args(r#"SET k """#).unwrap(), ["SET", "k", ""]);
        assert!(split_args("GET \"x").is_err());
    }

    #[test]
    fn builds_urls_with_encoded_credentials() {
        let mut source = DataSource::blank(1, "r", Kind::Redis);
        source.password = "p@ss:word".into();
        assert_eq!(url_for(&source), "redis://:p%40ss%3Aword@localhost:6379/0");
        source.user = "app".into();
        source.database = "db3".into();
        source.ssl = Ssl::Require;
        assert_eq!(
            url_for(&source),
            "rediss://app:p%40ss%3Aword@localhost:6379/3#insecure"
        );
    }
}
