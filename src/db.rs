use rusqlite::{Connection, types::ValueRef};
use std::time::{Duration, Instant};

pub const ROW_LIMIT: usize = 500;
pub const DEFAULT_SQL: &str = "-- Explore your local workspace\nSELECT id, name, email, country, plan\nFROM customers\nORDER BY id;";
pub const ORDERS_SQL: &str = "SELECT o.id, c.name AS customer, o.total, o.status\nFROM orders o\nJOIN customers c ON c.id = o.customer_id\nORDER BY o.total DESC;";

#[derive(Clone, Debug)]
pub struct QueryResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub elapsed: Duration,
    pub truncated: bool,
}

impl QueryResult {
    pub fn csv(&self) -> String {
        fn escape(value: &str) -> String {
            format!("\"{}\"", value.replace('"', "\"\""))
        }
        std::iter::once(&self.columns)
            .chain(self.rows.iter())
            .map(|row| row.iter().map(|v| escape(v)).collect::<Vec<_>>().join(","))
            .collect::<Vec<_>>()
            .join("\r\n")
    }
}

#[derive(Clone, Debug)]
pub struct ColumnInfo {
    pub name: String,
    pub ty: String,
    pub primary_key: bool,
    pub not_null: bool,
}

#[derive(Clone, Debug)]
pub struct TableInfo {
    pub name: String,
    pub columns: Vec<ColumnInfo>,
    pub ddl: String,
}

/// Tables of the demo database with their columns and `CREATE` statement.
pub fn schema() -> Result<Vec<TableInfo>, String> {
    let connection = demo_connection().map_err(|e| e.to_string())?;
    read_schema(&connection).map_err(|e| e.to_string())
}

fn read_schema(connection: &Connection) -> rusqlite::Result<Vec<TableInfo>> {
    let mut tables = connection.prepare(
        "SELECT name, sql FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
    )?;
    let tables = tables
        .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    tables
        .into_iter()
        .map(|(name, ddl)| {
            let mut info = connection.prepare("SELECT name, type, \"notnull\", pk FROM pragma_table_info(?1)")?;
            let columns = info
                .query_map([&name], |row| {
                    Ok(ColumnInfo {
                        name: row.get(0)?,
                        ty: row.get::<_, String>(1)?.to_lowercase(),
                        not_null: row.get::<_, i64>(2)? != 0,
                        primary_key: row.get::<_, i64>(3)? != 0,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(TableInfo { name, columns, ddl: format!("{ddl};") })
        })
        .collect()
}

/// Each query owns a fresh demo connection on the worker thread.
/// No external credentials, files, or network access are involved.
pub fn query(sql: &str) -> Result<QueryResult, String> {
    let connection = demo_connection().map_err(|e| e.to_string())?;
    execute(&connection, sql)
}

fn demo_connection() -> rusqlite::Result<Connection> {
    let connection = Connection::open_in_memory()?;
    connection.execute_batch(include_str!("../assets/demo.sql"))?;
    connection.pragma_update(None, "query_only", true)?;
    Ok(connection)
}

fn execute(connection: &Connection, sql: &str) -> Result<QueryResult, String> {
    let start = Instant::now();
    let deadline = start + Duration::from_secs(3);
    let _ = connection.progress_handler(1000, Some(move || Instant::now() >= deadline));
    let mut statement = connection.prepare(sql).map_err(|e| e.to_string())?;
    if !statement.readonly() || statement.column_count() == 0 {
        return Err("Demo workspace is read-only. Run a SELECT query.".into());
    }
    let columns = statement
        .column_names()
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let mut cursor = statement.query([]).map_err(|e| e.to_string())?;
    let mut rows = Vec::new();
    let mut truncated = false;
    while let Some(row) = cursor.next().map_err(|e| e.to_string())? {
        if rows.len() == ROW_LIMIT {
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
            .map_err(|e| e.to_string())?;
        rows.push(values);
    }
    Ok(QueryResult {
        columns,
        rows,
        elapsed: start.elapsed(),
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_query_and_join_work() {
        let customers = query(DEFAULT_SQL).unwrap();
        assert_eq!(
            customers.columns,
            ["id", "name", "email", "country", "plan"]
        );
        assert_eq!(customers.rows.len(), 12);
        assert_eq!(query(ORDERS_SQL).unwrap().rows.len(), 8);
    }

    #[test]
    fn rejects_writes_and_invalid_sql() {
        for sql in [
            "DELETE FROM customers RETURNING id",
            "DROP TABLE orders",
            "ATTACH DATABASE ':memory:' AS other",
            "not sql",
        ] {
            assert!(query(sql).is_err(), "{sql}");
        }
    }

    #[test]
    fn preserves_headers_for_empty_results_and_formats_values() {
        let result = query("SELECT id FROM customers WHERE 0").unwrap();
        assert_eq!(result.columns, ["id"]);
        assert!(result.rows.is_empty());
        assert_eq!(
            query("SELECT NULL, 42, 1.5, x'ABCD'").unwrap().rows[0],
            ["NULL", "42", "1.5", "<blob: 2 bytes>"]
        );
    }

    #[test]
    fn schema_lists_tables_columns_and_ddl() {
        let tables = schema().unwrap();
        let names: Vec<_> = tables.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["customers", "orders", "products"]);
        let id = &tables[0].columns[0];
        assert_eq!((id.name.as_str(), id.ty.as_str(), id.primary_key), ("id", "integer", true));
        assert!(tables[1].ddl.starts_with("CREATE TABLE orders"));
    }

    #[test]
    fn limits_large_results() {
        let result = query("WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<600) SELECT x FROM n").unwrap();
        assert_eq!(result.rows.len(), ROW_LIMIT);
        assert!(result.truncated);
    }

    #[test]
    fn csv_escapes_quotes_commas_and_newlines() {
        let result =
            query("SELECT 'a,b' AS label, 'say \"hi\"' AS note, char(10) AS newline").unwrap();
        assert_eq!(
            result.csv(),
            "\"label\",\"note\",\"newline\"\r\n\"a,b\",\"say \"\"hi\"\"\",\"\n\""
        );
    }
}
