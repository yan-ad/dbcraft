//! Native MongoDB driver (official Rust driver, wire protocol OP_MSG; servers 4.0 → current).
//!
//! The console understands a practical subset of mongosh syntax:
//! `use <db>`, `show dbs|collections`, `db.<coll>.find/findOne/aggregate/countDocuments/distinct/
//! insertOne/insertMany/updateOne/updateMany/replaceOne/deleteOne/deleteMany/createIndex/
//! getIndexes/drop`, chained `.sort() .limit() .skip()`, `db.getCollection("a.b")`,
//! `db.runCommand({...})`, and a bare JSON document, which is sent as a command.
//! Arguments are JSON5 (unquoted keys, single quotes, trailing commas) with the usual shell
//! helpers (`ObjectId`, `ISODate`, `NumberLong`, …) and extended JSON (`{"$oid": …}`).
use crate::db::*;
use mongodb::{
    bson::{self, Bson, Document, doc},
    sync::Client,
};
use std::time::{Duration, Instant};

pub struct Mongo {
    client: Client,
    pub version: String,
    db: String,
}

fn message(error: mongodb::error::Error) -> String {
    let text = error.to_string();
    if text.contains("MaxTimeMSExpired") || text.contains("operation exceeded time limit") {
        return "Query timed out and was cancelled.".into();
    }
    text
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

fn uri_for(source: &DataSource) -> String {
    let timeout = source.connect_timeout().as_millis().max(8000);
    let params = &format!(
        "serverSelectionTimeoutMS={timeout}&connectTimeoutMS={timeout}&appName={}",
        source.prop("appName").unwrap_or("dbcraft")
    );
    if !source.url.trim().is_empty() {
        let url = source.url.trim();
        let glue = if url.contains('?') {
            '&'
        } else if url
            .rsplit_once("://")
            .is_some_and(|(_, rest)| rest.contains('/'))
        {
            '?'
        } else {
            return format!("{url}/?{params}");
        };
        return if url.contains("serverSelectionTimeoutMS") {
            url.to_owned()
        } else {
            format!("{url}{glue}{params}")
        };
    }
    let no_auth = source.auth == Auth::None || source.user.is_empty();
    let auth = if no_auth {
        String::new()
    } else {
        format!("{}:{}@", encode(&source.user), encode(&source.password))
    };
    let host = if source.host.is_empty() {
        "localhost"
    } else {
        &source.host
    };
    let port = if source.port == 0 { 27017 } else { source.port };
    let mut tls = match source.ssl {
        Ssl::Disable | Ssl::Prefer => String::new(),
        Ssl::Require => "&tls=true&tlsAllowInvalidCertificates=true".to_owned(),
        Ssl::VerifyCa => "&tls=true&tlsAllowInvalidHostnames=true".to_owned(),
        Ssl::VerifyFull => "&tls=true".to_owned(),
    };
    if !tls.is_empty() {
        if !source.ca_file.trim().is_empty() {
            tls.push_str(&format!(
                "&tlsCAFile={}",
                encode(&crate::net::expand(&source.ca_file).to_string_lossy())
            ));
        }
        if let Some(file) = client_pem(source) {
            tls.push_str(&format!("&tlsCertificateKeyFile={}", encode(&file)));
        }
    }
    let auth_source = if no_auth {
        String::new()
    } else {
        format!(
            "&authSource={}",
            encode(source.prop("authSource").unwrap_or("admin"))
        )
    };
    let mut extra = String::new();
    for name in ["replicaSet", "readPreference"] {
        if let Some(value) = source.prop(name) {
            extra.push_str(&format!("&{name}={}", encode(value)));
        }
    }
    let direct = if source.prop("replicaSet").is_some() {
        ""
    } else {
        "directConnection=true&"
    };
    format!("mongodb://{auth}{host}:{port}/?{direct}{params}{auth_source}{tls}{extra}")
}

/// MongoDB wants certificate and key in one PEM file; build it from the two fields.
fn client_pem(source: &DataSource) -> Option<String> {
    let (cert, key) = crate::net::client_identity(source).ok().flatten()?;
    let path = std::env::temp_dir().join(format!("dbcraft-mongo-{}.pem", std::process::id()));
    let mut pem = cert;
    pem.push(b'\n');
    pem.extend(key);
    std::fs::write(&path, pem).ok()?;
    Some(path.to_string_lossy().into_owned())
}

pub fn connect(source: &DataSource) -> Result<Mongo, String> {
    let client = Client::with_uri_str(uri_for(source)).map_err(message)?;
    let build = client
        .database("admin")
        .run_command(doc! { "buildInfo": 1 })
        .run()
        .map_err(message)?;
    let version = build.get_str("version").unwrap_or("unknown").to_owned();
    let db = if source.database.is_empty() {
        "test".to_owned()
    } else {
        source.database.clone()
    };
    Ok(Mongo {
        client,
        version,
        db,
    })
}

pub fn list_schemas(mongo: &mut Mongo) -> Result<Vec<String>, String> {
    mongo.client.list_database_names().run().map_err(message)
}

fn type_name(value: &Bson) -> &'static str {
    match value {
        Bson::Double(_) => "double",
        Bson::String(_) => "string",
        Bson::Array(_) => "array",
        Bson::Document(_) => "object",
        Bson::Boolean(_) => "bool",
        Bson::Null => "null",
        Bson::Int32(_) => "int",
        Bson::Int64(_) => "long",
        Bson::DateTime(_) => "date",
        Bson::ObjectId(_) => "objectId",
        Bson::Decimal128(_) => "decimal",
        Bson::Binary(_) => "binData",
        Bson::RegularExpression(_) => "regex",
        Bson::Timestamp(_) => "timestamp",
        _ => "mixed",
    }
}

const SYSTEM_DBS: [&str; 3] = ["admin", "local", "config"];

pub fn schema(mongo: &mut Mongo, source: &DataSource) -> Result<Vec<TableInfo>, String> {
    let databases = if !source.schemas.is_empty() {
        source.schemas.clone()
    } else if !source.database.is_empty() {
        vec![source.database.clone()]
    } else {
        list_schemas(mongo).or_else(|_| Ok::<_, String>(vec![mongo.db.clone()]))?
    };
    let mut result = Vec::new();
    for db_name in databases {
        let db = mongo.client.database(&db_name);
        let specs = match db.list_collections().run() {
            Ok(cursor) => cursor.collect::<Result<Vec<_>, _>>().map_err(message)?,
            Err(error) => return Err(message(error)),
        };
        for spec in specs {
            let is_view = matches!(spec.collection_type, mongodb::results::CollectionType::View);
            let kind = if is_view {
                ObjectKind::View
            } else {
                ObjectKind::Table
            };
            let mut info = TableInfo::new(&db_name, &spec.name, kind, true);
            info.system =
                SYSTEM_DBS.contains(&db_name.as_str()) || spec.name.starts_with("system.");
            let coll = db.collection::<Document>(&spec.name);

            // Fields are inferred from a small sample, like DataGrip's MongoDB support.
            let mut seen: Vec<(String, &'static str)> = Vec::new();
            if let Ok(cursor) = coll.find(doc! {}).limit(20).run() {
                for document in cursor.flatten() {
                    for (key, value) in &document {
                        if !seen.iter().any(|(k, _)| k == key) {
                            seen.push((key.clone(), type_name(value)));
                        }
                    }
                }
            }
            info.columns = seen
                .into_iter()
                .map(|(name, ty)| ColumnInfo {
                    primary_key: name == "_id",
                    not_null: name == "_id",
                    name,
                    ty: ty.into(),
                    default: None,
                    auto_increment: false,
                })
                .collect();

            let quoted = serde_json::Value::String(spec.name.clone());
            let mut ddl = if is_view {
                let view_on = spec.options.view_on.clone().unwrap_or_default();
                let pipeline =
                    serde_json::to_string(&spec.options.pipeline.clone().unwrap_or_default())
                        .unwrap_or_default();
                format!(
                    "db.createView({quoted}, {}, {pipeline});",
                    serde_json::Value::String(view_on)
                )
            } else {
                format!("db.createCollection({quoted});")
            };
            if !is_view && let Ok(cursor) = coll.list_indexes().run() {
                for model in cursor.flatten() {
                    let options = model.options.clone().unwrap_or_default();
                    let name = options.name.clone().unwrap_or_default();
                    let columns: Vec<String> = model.keys.keys().cloned().collect();
                    let unique = options.unique.unwrap_or(false) || name == "_id_";
                    let index = IndexInfo {
                        primary: name == "_id_",
                        unique,
                        name: name.clone(),
                        columns,
                    };
                    if unique {
                        info.keys.push(index.clone());
                    }
                    if name != "_id_" {
                        let keys = serde_json::to_string(&model.keys).unwrap_or_default();
                        let extra = if unique {
                            format!(
                                ", {{\"unique\": true, \"name\": {}}}",
                                serde_json::Value::String(name)
                            )
                        } else {
                            format!(", {{\"name\": {}}}", serde_json::Value::String(name))
                        };
                        ddl.push_str(&format!(
                            "\ndb.getCollection({quoted}).createIndex({keys}{extra});"
                        ));
                    }
                    info.indexes.push(index);
                }
            }
            info.ddl = ddl;
            result.push(info);
        }
    }
    Ok(result)
}

// ---- console ---------------------------------------------------------------------

/// Splits a script into statements at newlines / semicolons outside brackets and strings.
/// A line starting with `.` continues the previous statement (`db.a.find()\n  .limit(1)`).
fn split_statements(script: &str) -> Vec<String> {
    let chars: Vec<char> = script.chars().collect();
    let mut statements = Vec::new();
    let mut current = String::new();
    let (mut depth, mut quote) = (0i32, None::<char>);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            current.push(c);
            if c == '\\' && i + 1 < chars.len() {
                i += 1;
                current.push(chars[i]);
            } else if c == q {
                quote = None;
            }
        } else if c == '/' && chars.get(i + 1) == Some(&'/') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        } else {
            match c {
                '"' | '\'' | '`' => {
                    quote = Some(c);
                    current.push(c);
                }
                '{' | '[' | '(' => {
                    depth += 1;
                    current.push(c);
                }
                '}' | ']' | ')' => {
                    depth -= 1;
                    current.push(c);
                }
                '\n' | ';' if depth <= 0 => {
                    let rest: String = chars[i + 1..]
                        .iter()
                        .skip_while(|c| c.is_whitespace())
                        .take(1)
                        .collect();
                    if c == '\n' && rest == "." {
                        // continuation line
                    } else if !current.trim().is_empty() {
                        statements.push(std::mem::take(&mut current).trim().to_owned());
                    } else {
                        current.clear();
                    }
                }
                _ => current.push(c),
            }
        }
        i += 1;
    }
    if !current.trim().is_empty() {
        statements.push(current.trim().to_owned());
    }
    statements
}

/// `ObjectId("…")`, `ISODate("…")`, `NumberLong(5)` … → extended JSON.
fn rewrite_helpers(input: &str) -> String {
    const HELPERS: [(&str, &str); 9] = [
        ("ObjectId", "$oid"),
        ("ISODate", "$date"),
        ("Date", "$date"),
        ("NumberLong", "$numberLong"),
        ("NumberInt", "$numberInt"),
        ("NumberDecimal", "$numberDecimal"),
        ("UUID", "$uuid"),
        ("Timestamp", "$timestamp"),
        ("NumberDouble", "$numberDouble"),
    ];
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::new();
    let (mut i, mut quote) = (0, None::<char>);
    'outer: while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            out.push(c);
            if c == '\\' && i + 1 < chars.len() {
                i += 1;
                out.push(chars[i]);
            } else if c == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if c == '"' || c == '\'' {
            quote = Some(c);
            out.push(c);
            i += 1;
            continue;
        }
        for (name, key) in HELPERS {
            let rest: String = chars[i..].iter().take(name.len()).collect();
            let boundary = i == 0
                || !(chars[i - 1].is_alphanumeric() || chars[i - 1] == '_' || chars[i - 1] == '$');
            if rest == name && boundary && chars.get(i + name.len()) == Some(&'(') {
                // find the matching ')'
                let mut depth = 0;
                let mut j = i + name.len();
                let mut inner_quote = None::<char>;
                while j < chars.len() {
                    let d = chars[j];
                    match (inner_quote, d) {
                        (Some(q), d) if d == q => inner_quote = None,
                        (Some(_), _) => {}
                        (None, '"' | '\'') => inner_quote = Some(d),
                        (None, '(') => depth += 1,
                        (None, ')') => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    j += 1;
                }
                let argument: String = chars[i + name.len() + 1..j.min(chars.len())]
                    .iter()
                    .collect::<String>()
                    .trim()
                    .to_owned();
                let quoted = if argument.starts_with('"') || argument.starts_with('\'') {
                    argument.clone()
                } else if argument.is_empty() {
                    "\"\"".into()
                } else {
                    format!("\"{argument}\"")
                };
                out.push_str(&format!("{{\"{key}\": {quoted}}}"));
                i = j + 1;
                continue 'outer;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

fn to_bson(text: &str) -> Result<Bson, String> {
    let value: serde_json::Value = json5::from_str(&rewrite_helpers(text))
        .map_err(|e| format!("Cannot parse `{}`: {e}", text.trim()))?;
    Bson::try_from(value).map_err(|e| format!("Invalid value `{}`: {e}", text.trim()))
}

fn to_document(text: &str) -> Result<Document, String> {
    match to_bson(text)? {
        Bson::Document(doc) => Ok(doc),
        other => Err(format!("Expected an object but got {}.", type_name(&other))),
    }
}

/// Splits `a, {b: [1,2]}, "c,d"` at top-level commas.
fn split_args(text: &str) -> Vec<String> {
    let (mut depth, mut quote) = (0i32, None::<char>);
    let mut args = Vec::new();
    let mut current = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => {
                quote = None;
                current.push(c);
            }
            (Some(_), '\\') => {
                current.push(c);
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            (Some(_), _) => current.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                current.push(c);
            }
            (None, '(' | '[' | '{') => {
                depth += 1;
                current.push(c);
            }
            (None, ')' | ']' | '}') => {
                depth -= 1;
                current.push(c);
            }
            (None, ',') if depth == 0 => args.push(std::mem::take(&mut current)),
            _ => current.push(c),
        }
    }
    if !current.trim().is_empty() {
        args.push(current);
    }
    args.into_iter().map(|a| a.trim().to_owned()).collect()
}

/// `db.a.b.find({x: 1}).limit(5)` → [("a.b", None) …] — returns (collection, methods).
struct Call {
    name: String,
    args: Vec<String>,
}

fn parse_chain(statement: &str) -> Result<(Option<String>, Vec<Call>), String> {
    let rest = statement
        .strip_prefix("db")
        .ok_or("Statements must start with `db`.")?;
    let chars: Vec<char> = rest.chars().collect();
    let mut segments: Vec<(String, Option<String>)> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            c if c.is_whitespace() => i += 1,
            '.' => {
                i += 1;
                while i < chars.len() && chars[i].is_whitespace() {
                    i += 1;
                }
                let start = i;
                while i < chars.len()
                    && (chars[i].is_alphanumeric()
                        || chars[i] == '_'
                        || chars[i] == '$'
                        || chars[i] == '-')
                {
                    i += 1;
                }
                let name: String = chars[start..i].iter().collect();
                if name.is_empty() {
                    return Err("Expected a name after `.`".into());
                }
                let mut args = None;
                if chars.get(i) == Some(&'(') {
                    let (mut depth, mut quote) = (0i32, None::<char>);
                    let open = i;
                    while i < chars.len() {
                        let c = chars[i];
                        match (quote, c) {
                            (Some(q), c) if c == q => quote = None,
                            (Some(_), '\\') => i += 1,
                            (Some(_), _) => {}
                            (None, '"' | '\'') => quote = Some(c),
                            (None, '(') => depth += 1,
                            (None, ')') => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                        i += 1;
                    }
                    if depth != 0 {
                        return Err("Unbalanced parentheses.".into());
                    }
                    args = Some(chars[open + 1..i].iter().collect::<String>());
                    i += 1;
                }
                segments.push((name, args));
            }
            other => return Err(format!("Unexpected `{other}` in `{statement}`")),
        }
    }
    let mut collection = None;
    let mut calls = Vec::new();
    let mut names: Vec<String> = Vec::new();
    for (name, args) in segments {
        match args {
            None => names.push(name),
            Some(args) => {
                let args = split_args(&args);
                if collection.is_none() && !names.is_empty() {
                    collection = Some(names.join("."));
                    names.clear();
                }
                if name == "getCollection" && collection.is_none() {
                    let arg = args.first().ok_or("getCollection needs a name")?;
                    match to_bson(arg)? {
                        Bson::String(s) => collection = Some(s),
                        _ => return Err("getCollection expects a string.".into()),
                    }
                    continue;
                }
                calls.push(Call { name, args });
            }
        }
    }
    if collection.is_none() && !names.is_empty() {
        collection = Some(names.join("."));
    }
    Ok((collection, calls))
}

fn bson_text(value: &Bson) -> String {
    match value {
        Bson::String(s) => s.clone(),
        Bson::Null | Bson::Undefined => "NULL".into(),
        Bson::Int32(v) => v.to_string(),
        Bson::Int64(v) => v.to_string(),
        Bson::Double(v) => v.to_string(),
        Bson::Boolean(v) => v.to_string(),
        Bson::ObjectId(id) => id.to_hex(),
        Bson::DateTime(date) => date
            .try_to_rfc3339_string()
            .unwrap_or_else(|_| date.to_string()),
        Bson::Decimal128(d) => d.to_string(),
        Bson::Binary(b) => format!("<binary: {} bytes>", b.bytes.len()),
        other => serde_json::to_string(&other.clone().into_relaxed_extjson()).unwrap_or_default(),
    }
}

fn documents_table(documents: Vec<Document>, start: Instant, limit: usize) -> Outcome {
    let truncated = documents.len() > limit;
    let documents: Vec<Document> = documents.into_iter().take(limit).collect();
    let mut columns: Vec<String> = Vec::new();
    for document in &documents {
        for key in document.keys() {
            if !columns.contains(key) {
                columns.push(key.clone());
            }
        }
    }
    if let Some(position) = columns.iter().position(|c| c == "_id") {
        let id = columns.remove(position);
        columns.insert(0, id);
    }
    if columns.is_empty() {
        columns.push("result".into());
    }
    let rows = documents
        .iter()
        .map(|d| {
            columns
                .iter()
                .map(|c| d.get(c).map_or_else(String::new, bson_text))
                .collect()
        })
        .collect();
    Outcome::Rows(QueryResult {
        columns,
        rows,
        elapsed: start.elapsed(),
        truncated,
    })
}

fn single(column: &str, value: String, start: Instant) -> Outcome {
    Outcome::Rows(QueryResult {
        columns: vec![column.into()],
        rows: vec![vec![value]],
        elapsed: start.elapsed(),
        truncated: false,
    })
}

fn done(text: impl Into<String>, start: Instant) -> Outcome {
    Outcome::Done {
        message: text.into(),
        elapsed: start.elapsed(),
    }
}

pub fn run(mongo: &mut Mongo, script: &str, limits: Limits) -> Result<Outcome, String> {
    let start = Instant::now();
    let mut last = None;
    for statement in split_statements(script) {
        last = Some(statement_outcome(mongo, &statement, limits, start)?);
    }
    last.ok_or_else(|| "Nothing to execute.".into())
}

fn statement_outcome(
    mongo: &mut Mongo,
    statement: &str,
    limits: Limits,
    start: Instant,
) -> Result<Outcome, String> {
    let lower = statement.to_ascii_lowercase();
    if let Some(name) = lower
        .strip_prefix("use ")
        .map(|_| statement[4..].trim().trim_matches(['"', '\'']).to_owned())
    {
        mongo.db = name.clone();
        return Ok(done(format!("Switched to database {name}"), start));
    }
    match lower.as_str() {
        "show dbs" | "show databases" => {
            let names = list_schemas(mongo)?;
            return Ok(documents_table(
                names.into_iter().map(|n| doc! { "name": n }).collect(),
                start,
                limits.row_limit,
            ));
        }
        "show collections" | "show tables" => {
            let names = mongo
                .client
                .database(&mongo.db)
                .list_collection_names()
                .run()
                .map_err(message)?;
            return Ok(documents_table(
                names.into_iter().map(|n| doc! { "name": n }).collect(),
                start,
                limits.row_limit,
            ));
        }
        _ => {}
    }
    let timeout = Duration::from_secs(limits.timeout_secs.max(1));
    let db = mongo.client.database(&mongo.db);
    if statement.starts_with('{') {
        let command = to_document(statement)?;
        let reply = db.run_command(command).run().map_err(message)?;
        return Ok(documents_table(vec![reply], start, limits.row_limit));
    }

    let (collection, calls) = parse_chain(statement)?;
    let arg = |call: &Call, index: usize| -> Result<Option<Document>, String> {
        call.args.get(index).map(|a| to_document(a)).transpose()
    };

    let Some(collection) = collection else {
        // database-level helpers: db.runCommand(...), db.getCollectionNames(), db.dropDatabase()
        let call = calls.first().ok_or("Nothing to execute.")?;
        return match call.name.as_str() {
            "runCommand" => {
                let reply = db
                    .run_command(arg(call, 0)?.ok_or("runCommand needs a command document")?)
                    .run()
                    .map_err(message)?;
                Ok(documents_table(vec![reply], start, limits.row_limit))
            }
            "getCollectionNames" => {
                let names = db.list_collection_names().run().map_err(message)?;
                Ok(documents_table(
                    names.into_iter().map(|n| doc! { "name": n }).collect(),
                    start,
                    limits.row_limit,
                ))
            }
            "createCollection" => {
                let name = match to_bson(call.args.first().ok_or("createCollection needs a name")?)?
                {
                    Bson::String(s) => s,
                    _ => return Err("createCollection expects a string.".into()),
                };
                db.create_collection(&name).run().map_err(message)?;
                Ok(done(format!("Collection \"{name}\" created"), start))
            }
            "dropDatabase" => {
                db.drop().run().map_err(message)?;
                Ok(done(format!("Database \"{}\" dropped", mongo.db), start))
            }
            other => Err(format!("`db.{other}()` is not supported.")),
        };
    };

    let coll = db.collection::<Document>(&collection);
    let mut calls = calls.into_iter();
    let main = calls
        .next()
        .ok_or_else(|| format!("Missing a method after `db.{collection}`; try `.find({{}})`."))?;
    let (mut sort, mut limit, mut skip) = (None::<Document>, None::<i64>, None::<u64>);
    for modifier in calls {
        match modifier.name.as_str() {
            "sort" => sort = arg(&modifier, 0)?,
            "limit" => limit = modifier.args.first().and_then(|a| a.trim().parse().ok()),
            "skip" => skip = modifier.args.first().and_then(|a| a.trim().parse().ok()),
            "toArray" | "pretty" | "forEach" | "hint" | "explain" => {}
            "count" | "itcount" => {
                let n = coll
                    .count_documents(arg(&main, 0)?.unwrap_or_default())
                    .run()
                    .map_err(message)?;
                return Ok(single("count", n.to_string(), start));
            }
            other => {
                return Err(format!(
                    "`.{other}()` is not supported after `{}`.",
                    main.name
                ));
            }
        }
    }

    match main.name.as_str() {
        "find" | "findOne" => {
            let one = main.name == "findOne";
            let mut find = coll
                .find(arg(&main, 0)?.unwrap_or_default())
                .max_time(timeout);
            if let Some(projection) = arg(&main, 1)? {
                find = find.projection(projection);
            }
            if let Some(sort) = sort {
                find = find.sort(sort);
            }
            if let Some(skip) = skip {
                find = find.skip(skip);
            }
            let wanted = if one {
                1
            } else {
                limit
                    .filter(|l| *l > 0)
                    .map_or(limits.row_limit as i64 + 1, |l| {
                        l.min(limits.row_limit as i64 + 1)
                    })
            };
            find = find.limit(wanted);
            let documents = find
                .run()
                .map_err(message)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(message)?;
            Ok(documents_table(documents, start, limits.row_limit))
        }
        "aggregate" => {
            let pipeline = match to_bson(
                main.args
                    .first()
                    .ok_or("aggregate needs a pipeline array")?,
            )? {
                Bson::Array(stages) => stages
                    .into_iter()
                    .map(|s| match s {
                        Bson::Document(d) => Ok(d),
                        _ => Err("Pipeline stages must be objects.".to_owned()),
                    })
                    .collect::<Result<Vec<_>, _>>()?,
                _ => return Err("aggregate expects an array of stages.".into()),
            };
            let cursor = coll
                .aggregate(pipeline)
                .max_time(timeout)
                .run()
                .map_err(message)?;
            let documents = cursor
                .take(limits.row_limit + 1)
                .collect::<Result<Vec<_>, _>>()
                .map_err(message)?;
            Ok(documents_table(documents, start, limits.row_limit))
        }
        "countDocuments" | "count" => {
            let n = coll
                .count_documents(arg(&main, 0)?.unwrap_or_default())
                .max_time(timeout)
                .run()
                .map_err(message)?;
            Ok(single("count", n.to_string(), start))
        }
        "estimatedDocumentCount" => {
            let n = coll.estimated_document_count().run().map_err(message)?;
            Ok(single("count", n.to_string(), start))
        }
        "distinct" => {
            let field = match to_bson(main.args.first().ok_or("distinct needs a field name")?)? {
                Bson::String(s) => s,
                _ => return Err("distinct expects a field name string.".into()),
            };
            let values = coll
                .distinct(&field, arg(&main, 1)?.unwrap_or_default())
                .run()
                .map_err(message)?;
            Ok(documents_table(
                values
                    .iter()
                    .map(|v| doc! { field.clone(): v.clone() })
                    .collect(),
                start,
                limits.row_limit,
            ))
        }
        "insertOne" => {
            let result = coll
                .insert_one(arg(&main, 0)?.ok_or("insertOne needs a document")?)
                .run()
                .map_err(message)?;
            Ok(done(
                format!(
                    "1 document inserted (_id: {})",
                    bson_text(&result.inserted_id)
                ),
                start,
            ))
        }
        "insertMany" => {
            let documents = match to_bson(main.args.first().ok_or("insertMany needs an array")?)? {
                Bson::Array(items) => items
                    .into_iter()
                    .filter_map(|b| {
                        if let Bson::Document(d) = b {
                            Some(d)
                        } else {
                            None
                        }
                    })
                    .collect::<Vec<_>>(),
                _ => return Err("insertMany expects an array of documents.".into()),
            };
            let result = coll.insert_many(documents).run().map_err(message)?;
            Ok(done(
                format!("{} documents inserted", result.inserted_ids.len()),
                start,
            ))
        }
        name @ ("updateOne" | "updateMany") => {
            let filter = arg(&main, 0)?.unwrap_or_default();
            let update =
                arg(&main, 1)?.ok_or("update needs an update document, e.g. {$set: {a: 1}}")?;
            let upsert = arg(&main, 2)?
                .and_then(|o| o.get_bool("upsert").ok())
                .unwrap_or(false);
            let result = if name == "updateOne" {
                coll.update_one(filter, update).upsert(upsert).run()
            } else {
                coll.update_many(filter, update).upsert(upsert).run()
            }
            .map_err(message)?;
            Ok(done(
                format!(
                    "Matched {}, modified {}",
                    result.matched_count, result.modified_count
                ),
                start,
            ))
        }
        "replaceOne" => {
            let result = coll
                .replace_one(
                    arg(&main, 0)?.unwrap_or_default(),
                    arg(&main, 1)?.ok_or("replaceOne needs a replacement document")?,
                )
                .run()
                .map_err(message)?;
            Ok(done(
                format!(
                    "Matched {}, modified {}",
                    result.matched_count, result.modified_count
                ),
                start,
            ))
        }
        "deleteOne" => {
            let result = coll
                .delete_one(arg(&main, 0)?.unwrap_or_default())
                .run()
                .map_err(message)?;
            Ok(done(
                format!("{} documents deleted", result.deleted_count),
                start,
            ))
        }
        "deleteMany" => {
            let result = coll
                .delete_many(arg(&main, 0)?.unwrap_or_default())
                .run()
                .map_err(message)?;
            Ok(done(
                format!("{} documents deleted", result.deleted_count),
                start,
            ))
        }
        "createIndex" => {
            let keys = arg(&main, 0)?.ok_or("createIndex needs a key document")?;
            let options = arg(&main, 1)?.unwrap_or_default();
            let model = mongodb::IndexModel::builder()
                .keys(keys)
                .options(
                    mongodb::options::IndexOptions::builder()
                        .unique(options.get_bool("unique").ok())
                        .name(options.get_str("name").ok().map(str::to_owned))
                        .build(),
                )
                .build();
            let created = coll.create_index(model).run().map_err(message)?;
            Ok(done(
                format!("Index \"{}\" created", created.index_name),
                start,
            ))
        }
        "getIndexes" => {
            let models = coll
                .list_indexes()
                .run()
                .map_err(message)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(message)?;
            let rows = models
                .into_iter()
                .map(|m| doc! { "name": m.options.as_ref().and_then(|o| o.name.clone()).unwrap_or_default(), "keys": Bson::Document(m.keys), "unique": m.options.and_then(|o| o.unique).unwrap_or(false) })
                .collect();
            Ok(documents_table(rows, start, limits.row_limit))
        }
        "renameCollection" => {
            let new = match to_bson(
                main.args
                    .first()
                    .ok_or("renameCollection needs a new name")?,
            )? {
                Bson::String(s) => s,
                _ => return Err("renameCollection expects a string.".into()),
            };
            let namespace = format!("{}.{collection}", mongo.db);
            mongo
                .client
                .database("admin")
                .run_command(
                    doc! { "renameCollection": namespace, "to": format!("{}.{new}", mongo.db) },
                )
                .run()
                .map_err(message)?;
            Ok(done(
                format!("Collection \"{collection}\" renamed to \"{new}\""),
                start,
            ))
        }
        "drop" => {
            coll.drop().run().map_err(message)?;
            Ok(done(format!("Collection \"{collection}\" dropped"), start))
        }
        other => Err(format!("`.{other}()` is not supported.")),
    }
}

#[allow(dead_code)]
fn _assert_bson_is_linked() -> Bson {
    bson::Bson::Null
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_multiline_statements_and_chains() {
        let script =
            "use shop\ndb.users.find({\n  a: 1\n})\n  .limit(5);\nshow collections // comment";
        let parts = split_statements(script);
        assert_eq!(parts.len(), 3, "{parts:?}");
        assert!(parts[1].contains(".limit(5)"));
    }

    #[test]
    fn parses_collection_names_with_dots_and_get_collection() {
        let (coll, calls) = parse_chain("db.system.users.find({a: 1}).limit(2)").unwrap();
        assert_eq!(coll.as_deref(), Some("system.users"));
        assert_eq!(
            calls.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            ["find", "limit"]
        );
        let (coll, _) = parse_chain("db.getCollection(\"a-b\").find()").unwrap();
        assert_eq!(coll.as_deref(), Some("a-b"));
    }

    #[test]
    fn converts_shell_helpers_and_json5() {
        let doc = to_document("{_id: ObjectId('65f1c0a2a1b2c3d4e5f60718'), n: NumberLong(5), 'x': [1, 2,], d: ISODate(\"2024-01-02T03:04:05Z\")}").unwrap();
        assert!(matches!(doc.get("_id"), Some(Bson::ObjectId(_))));
        assert!(matches!(doc.get("n"), Some(Bson::Int64(5))));
        assert!(matches!(doc.get("d"), Some(Bson::DateTime(_))));
        assert!(matches!(doc.get("x"), Some(Bson::Array(a)) if a.len() == 2));
    }

    #[test]
    fn builds_uris() {
        let mut source = DataSource::blank(1, "m", Kind::Mongo);
        source.user = "root".into();
        source.password = "p@ss".into();
        let uri = uri_for(&source);
        assert!(
            uri.starts_with("mongodb://root:p%40ss@localhost:27017/?directConnection=true"),
            "{uri}"
        );
        assert!(uri.contains("authSource=admin"));
    }
}
