//! Live driver tests against throwaway servers on 127.0.0.1:154xx/156xx.
//! Servers that are not running are skipped, so this is a no-op on machines without them.
use dbcraft::db::{self, DataSource, Kind, Limits, Outcome, Ssl, TableInfo};
use std::net::TcpStream;
use std::time::Duration;

fn up(port: u16) -> bool {
    TcpStream::connect_timeout(
        &format!("127.0.0.1:{port}").parse().unwrap(),
        Duration::from_millis(300),
    )
    .is_ok()
}

fn source(kind: Kind, port: u16, user: &str, password: &str, database: &str) -> DataSource {
    let mut s = DataSource::blank(1, "t", kind);
    s.host = "127.0.0.1".into();
    s.port = port;
    s.user = user.into();
    s.password = password.into();
    s.database = database.into();
    s.ssl = Ssl::Prefer;
    s
}

fn rows(conn: &mut db::Conn, sql: &str) -> Vec<Vec<String>> {
    match db::run(conn, sql, Limits::default(), false).unwrap_or_else(|e| panic!("{sql}: {e}")) {
        Outcome::Rows(r) => r.rows,
        Outcome::Done { message, .. } => panic!("{sql}: expected rows, got {message}"),
    }
}

fn find<'a>(tables: &'a [TableInfo], label: &str) -> &'a TableInfo {
    tables.iter().find(|t| t.label == label).unwrap_or_else(|| {
        panic!(
            "missing {label}: {:?}",
            tables.iter().map(|t| &t.name).collect::<Vec<_>>()
        )
    })
}

fn check_sql_schema(tables: &[TableInfo], auto_inc_ok: bool) {
    let members = find(tables, "members");
    assert!(
        members
            .columns
            .iter()
            .any(|c| c.name == "id" && c.primary_key),
        "pk flag"
    );
    let id = members.columns.iter().find(|c| c.name == "id").unwrap();
    assert_eq!(id.auto_increment, auto_inc_ok, "auto increment on id");
    let name = members.columns.iter().find(|c| c.name == "name").unwrap();
    assert!(
        name.default.as_deref().unwrap_or_default().contains("anon"),
        "default {:?}",
        name.default
    );
    assert!(
        members
            .keys
            .iter()
            .any(|k| k.primary && k.columns == ["id"]),
        "primary key"
    );
    assert!(
        members
            .keys
            .iter()
            .any(|k| !k.primary && k.columns == ["email"]),
        "unique key: {:?}",
        members.keys
    );
    let followups = find(tables, "followups");
    assert!(
        followups
            .keys
            .iter()
            .any(|k| k.columns == ["member_id", "template_id"]),
        "composite unique {:?}",
        followups.keys
    );
    assert!(
        followups
            .indexes
            .iter()
            .any(|i| i.name == "idx_followups_created" && !i.unique),
        "index {:?}",
        followups.indexes
    );
    assert_eq!(followups.foreign_keys.len(), 1, "fk");
    assert_eq!(followups.foreign_keys[0].columns, ["member_id"]);
    assert!(followups.foreign_keys[0].target.contains("members"));
    assert_eq!(followups.foreign_keys[0].target_columns, ["id"]);
    let view = find(tables, "active_members");
    assert_eq!(view.kind, db::ObjectKind::View);
    assert!(
        followups.ddl.to_uppercase().contains("CREATE TABLE"),
        "ddl {}",
        followups.ddl
    );
}

fn exercise_sql(conn: &mut db::Conn, src: &DataSource, auto_inc_ok: bool, sleep_sql: &str) {
    let tables = db::schema(conn, src).unwrap();
    check_sql_schema(&tables, auto_inc_ok);

    // data, NULL rendering, truncation
    let r = rows(conn, "SELECT id, email, name FROM members ORDER BY id");
    assert_eq!(r.len(), 2);
    assert_eq!(r[0][1], "a@x.io");
    let limited = match db::run(
        conn,
        "SELECT n FROM (SELECT 1 AS n UNION ALL SELECT 2 UNION ALL SELECT 3) t",
        Limits {
            row_limit: 2,
            timeout_secs: 5,
        },
        false,
    )
    .unwrap()
    {
        Outcome::Rows(r) => r,
        _ => panic!(),
    };
    assert_eq!((limited.rows.len(), limited.truncated), (2, true));

    // multi statement script: last result set wins; DML reports affected rows
    match db::run(conn, "UPDATE members SET sent_count = sent_count + 1; UPDATE members SET sent_count = sent_count + 1", Limits::default(), false).unwrap() {
        Outcome::Done { message, .. } => assert!(message.contains("Script"), "{message}"),
        _ => panic!(),
    }
    match db::run(
        conn,
        "UPDATE members SET sent_count = 7",
        Limits::default(),
        false,
    )
    .unwrap()
    {
        Outcome::Done { message, .. } => assert_eq!(message, "2 rows affected"),
        _ => panic!(),
    }

    // manual transaction: rollback discards, commit keeps
    db::run(
        conn,
        "UPDATE members SET sent_count = 100 WHERE id = 1",
        Limits::default(),
        true,
    )
    .unwrap();
    assert!(db::in_transaction(conn));
    db::finish_transaction(conn, false).unwrap();
    assert!(!db::in_transaction(conn));
    assert_eq!(
        rows(conn, "SELECT sent_count FROM members WHERE id = 1")[0][0],
        "7"
    );
    db::run(
        conn,
        "UPDATE members SET sent_count = 8 WHERE id = 1",
        Limits::default(),
        true,
    )
    .unwrap();
    db::finish_transaction(conn, true).unwrap();
    assert_eq!(
        rows(conn, "SELECT sent_count FROM members WHERE id = 1")[0][0],
        "8"
    );

    // errors are readable
    let error = db::run(conn, "SELECT * FROM nope_missing", Limits::default(), false)
        .err()
        .unwrap();
    assert!(error.to_lowercase().contains("nope_missing"), "{error}");

    // timeout
    let started = std::time::Instant::now();
    let error = db::run(
        conn,
        sleep_sql,
        Limits {
            row_limit: 10,
            timeout_secs: 1,
        },
        false,
    );
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "timeout did not fire"
    );
    if let Err(e) = &error {
        assert!(e.contains("timed out") || e.contains("cancel"), "{e}");
    }
}

#[test]
fn postgres_versions() {
    for (port, major) in [(15412u16, "12"), (15417, "17")] {
        if !up(port) {
            eprintln!("skip postgres {port}");
            continue;
        }
        let mut admin = db::open(&source(Kind::Postgres, port, "postgres", "test", "")).unwrap();
        assert!(admin.version().contains(major), "{}", admin.version());
        db::run(&mut admin, "DROP SCHEMA IF EXISTS dbc CASCADE; CREATE SCHEMA dbc;
            CREATE TABLE dbc.members (id serial PRIMARY KEY, email text NOT NULL UNIQUE, name text DEFAULT 'anon', sent_count int NOT NULL DEFAULT 0);
            CREATE TABLE dbc.followups (id bigserial PRIMARY KEY, member_id int NOT NULL REFERENCES dbc.members(id), template_id int, created_at timestamp DEFAULT now(), UNIQUE (member_id, template_id));
            CREATE INDEX idx_followups_created ON dbc.followups (created_at);
            CREATE VIEW dbc.active_members AS SELECT * FROM dbc.members WHERE sent_count > 0;
            INSERT INTO dbc.members (email, name) VALUES ('a@x.io', 'Ann'), ('b@x.io', NULL);", Limits::default(), false).unwrap();
        let mut src = source(Kind::Postgres, port, "postgres", "test", "");
        src.schemas = vec!["dbc".into()];
        let mut conn = db::open(&src).unwrap();
        db::run(&mut conn, "SET search_path = dbc", Limits::default(), false).unwrap();
        exercise_sql(&mut conn, &src, true, "SELECT pg_sleep(30)");
        assert!(
            db::list_schemas(&mut conn)
                .unwrap()
                .iter()
                .any(|s| s == "dbc")
        );
        // wrong password
        let bad = db::open(&source(Kind::Postgres, port, "postgres", "wrong", ""))
            .err()
            .unwrap();
        assert!(
            bad.to_lowercase().contains("password") || bad.contains("authentication"),
            "{bad}"
        );
    }
}

#[test]
fn mysql_and_mariadb_versions() {
    for (kind, port, tag) in [
        (Kind::MySql, 15357u16, "5.7"),
        (Kind::MySql, 15384, "8.4"),
        (Kind::MariaDb, 15306, "10.6"),
        (Kind::MariaDb, 15311, "11"),
    ] {
        if !up(port) {
            eprintln!("skip mysql {port}");
            continue;
        }
        // servers need a few seconds on first boot
        let mut admin = None;
        for _ in 0..40 {
            if let Ok(c) = db::open(&source(kind, port, "root", "test", "")) {
                admin = Some(c);
                break;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        let mut admin = admin.unwrap_or_else(|| panic!("mysql {tag} never became ready"));
        assert!(
            admin.version().contains(tag),
            "{} vs {tag}",
            admin.version()
        );
        db::run(&mut admin, "DROP DATABASE IF EXISTS dbc; CREATE DATABASE dbc;
            CREATE TABLE dbc.members (id INT AUTO_INCREMENT PRIMARY KEY, email VARCHAR(100) NOT NULL, name VARCHAR(50) DEFAULT 'anon', sent_count INT NOT NULL DEFAULT 0, UNIQUE KEY uq_email (email)) ENGINE=InnoDB;
            CREATE TABLE dbc.followups (id BIGINT AUTO_INCREMENT PRIMARY KEY, member_id INT NOT NULL, template_id INT, created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP, UNIQUE KEY uq_mt (member_id, template_id), KEY idx_followups_created (created_at), CONSTRAINT fk_member FOREIGN KEY (member_id) REFERENCES members(id)) ENGINE=InnoDB;
            CREATE VIEW dbc.active_members AS SELECT * FROM dbc.members WHERE sent_count > 0;
            INSERT INTO dbc.members (email, name) VALUES ('a@x.io', 'Ann'), ('b@x.io', NULL);", Limits::default(), false).unwrap();
        let src = source(kind, port, "root", "test", "dbc");
        let mut conn = db::open(&src).unwrap();
        exercise_sql(&mut conn, &src, true, "SELECT SLEEP(30)");
        assert!(
            db::list_schemas(&mut conn)
                .unwrap()
                .iter()
                .any(|s| s == "dbc")
        );
        let bad = db::open(&source(kind, port, "root", "wrong", ""))
            .err()
            .unwrap();
        assert!(
            bad.to_lowercase().contains("access denied") || bad.contains("1045"),
            "{bad}"
        );
    }
}

#[test]
fn redis_versions() {
    for (port, major) in [(15626u16, "6."), (15627, "7.")] {
        if !up(port) {
            eprintln!("skip redis {port}");
            continue;
        }
        let src = source(Kind::Redis, port, "", "", "");
        let mut conn = db::open(&src).unwrap();
        assert!(conn.version().contains(major), "{}", conn.version());
        let run = |c: &mut db::Conn, s: &str| db::run(c, s, Limits::default(), false);
        run(&mut conn, "FLUSHDB").unwrap();
        run(&mut conn, "SET user:1 \"hello world\"\nHSET user:2 name Ann age 30\nRPUSH q a b c\nSADD tags x y\nZADD board 1 one 2 two\nXADD ev * k v").unwrap();
        let tables = db::schema(&mut conn, &src).unwrap();
        assert_eq!(
            tables.len(),
            6,
            "{:?}",
            tables
                .iter()
                .map(|t| (&t.name, &t.note))
                .collect::<Vec<_>>()
        );
        assert_eq!(find(&tables, "user:2").note, "hash");
        for (key, expect) in [
            ("user:1", "hello world"),
            ("user:2", "Ann"),
            ("q", "b"),
            ("tags", "x"),
            ("board", "two"),
            ("ev", "k"),
        ] {
            let id = format!("db0.{key}");
            let text = Kind::Redis.browse(&id, 100);
            let r = rows(&mut conn, &text);
            assert!(
                r.iter().any(|row| row.iter().any(|c| c.contains(expect))),
                "{key}: {r:?}"
            );
        }
        let r = rows(&mut conn, "SCAN 0 MATCH user:* COUNT 100");
        assert_eq!(r.len(), 2);
        let err = db::run(&mut conn, "NOPE", Limits::default(), false)
            .err()
            .unwrap();
        assert!(err.to_lowercase().contains("unknown"), "{err}");
        run(&mut conn, "FLUSHDB").unwrap();
    }
}

#[test]
fn mongo_versions() {
    for (port, major) in [(15606u16, "6."), (15607, "7.")] {
        if !up(port) {
            eprintln!("skip mongo {port}");
            continue;
        }
        let mut src = source(Kind::Mongo, port, "", "", "dbc");
        src.user = String::new();
        let mut conn = db::open(&src).unwrap();
        assert!(conn.version().contains(major), "{}", conn.version());
        let run = |c: &mut db::Conn, s: &str| db::run(c, s, Limits::default(), false);
        run(&mut conn, "use dbc\ndb.members.drop()").ok();
        run(&mut conn, "db.members.insertMany([{email: 'a@x.io', name: 'Ann', n: 1}, {email: 'b@x.io', n: NumberLong(2)}])").unwrap();
        run(
            &mut conn,
            "db.members.createIndex({email: 1}, {unique: true, name: 'uq_email'})",
        )
        .unwrap();
        let tables = db::schema(&mut conn, &src).unwrap();
        let members = find(&tables, "members");
        assert!(
            members
                .columns
                .iter()
                .any(|c| c.name == "email" && c.ty == "string")
        );
        assert!(
            members
                .indexes
                .iter()
                .any(|i| i.name == "uq_email" && i.unique)
        );
        assert!(members.ddl.contains("createIndex"), "{}", members.ddl);
        let r = rows(
            &mut conn,
            "db.members.find({n: {$gte: 1}}).sort({email: -1}).limit(5)",
        );
        assert_eq!(r.len(), 2);
        assert_eq!(r[0][1], "b@x.io");
        assert_eq!(rows(&mut conn, "db.members.countDocuments({})")[0][0], "2");
        assert_eq!(
            rows(
                &mut conn,
                "db.members.aggregate([{$group: {_id: null, total: {$sum: '$n'}}}])"
            )[0][1],
            "3"
        );
        match run(&mut conn, "db.members.updateMany({}, {$set: {seen: true}})").unwrap() {
            Outcome::Done { message, .. } => assert_eq!(message, "Matched 2, modified 2"),
            _ => panic!(),
        }
        let browse = rows(&mut conn, &Kind::Mongo.browse("dbc.members", 10));
        assert_eq!(browse.len(), 2);
        let dup = run(&mut conn, "db.members.insertOne({email: 'a@x.io'})")
            .err()
            .unwrap();
        assert!(
            dup.contains("E11000") || dup.to_lowercase().contains("duplicate"),
            "{dup}"
        );
        run(&mut conn, "db.members.drop()").unwrap();
    }
}

/// TLS verification and the SSH tunnel; needs the TLS Postgres on 15500 and an sshd on 15022
/// (see DBCRAFT_CERTS for the CA file). Skipped otherwise.
#[test]
fn transport_options() {
    let (Some(dir), true, true) = (std::env::var_os("DBCRAFT_CERTS"), up(15500), up(15022)) else {
        eprintln!("skipping transport_options");
        return;
    };
    let ca = std::path::Path::new(&dir).join("ca.crt");
    let mut tls = source(Kind::Postgres, 15500, "postgres", "test", "");
    tls.host = "localhost".into();
    tls.ssl = Ssl::Require;
    assert!(db::test(&tls).is_ok(), "require without verification");
    tls.ssl = Ssl::VerifyFull;
    let untrusted = db::test(&tls).expect_err("self-signed must fail verification");
    eprintln!("verify without CA: {untrusted}");
    tls.ca_file = ca.to_string_lossy().into_owned();
    let ok = db::test(&tls).unwrap_or_else(|e| panic!("verify full with CA: {e}"));
    assert!(ok.version.contains("PostgreSQL"));
    tls.host = "127.0.0.1".into();
    assert!(
        db::test(&tls).is_err(),
        "full verification rejects a wrong host name"
    );
    tls.ssl = Ssl::VerifyCa;
    assert!(db::test(&tls).is_ok(), "verify CA ignores the host name");

    // The server only exists inside the docker network: reachable through the tunnel alone.
    let mut tunneled = source(Kind::Postgres, 5432, "postgres", "test", "");
    tunneled.host = "dbcraft-test-pgtls".into();
    tunneled.ssh.enabled = true;
    tunneled.ssh.host = "127.0.0.1".into();
    tunneled.ssh.port = 15022;
    tunneled.ssh.user = "tester".into();
    tunneled.ssh.auth = db::SshAuth::Password;
    tunneled.ssh.secret = "secret".into();
    let report = db::test(&tunneled).unwrap_or_else(|e| panic!("through the tunnel: {e}"));
    assert!(report.version.contains("PostgreSQL"));
    tunneled.ssh.secret = "wrong".into();
    let denied = db::test(&tunneled).expect_err("wrong ssh password");
    assert!(denied.contains("SSH tunnel failed"), "{denied}");
    // A live connection keeps its tunnel until closed.
    tunneled.ssh.secret = "secret".into();
    tunneled.id = 77;
    let mut conn = db::open(&tunneled).expect("open");
    assert_eq!(rows(&mut conn, "SELECT 1 + 1")[0][0], "2");
    drop(conn);
    dbcraft::net::close_tunnel(77);

    // Startup script and read-only apply to every connection.
    let mut ro = source(Kind::Postgres, 15500, "postgres", "test", "");
    ro.read_only = true;
    ro.time_zone = "Asia/Jakarta".into();
    ro.startup_script = "SET application_name = 'from_startup'".into();
    let mut conn = db::open(&ro).expect("open");
    assert_eq!(rows(&mut conn, "SHOW TIME ZONE")[0][0], "Asia/Jakarta");
    assert_eq!(
        rows(&mut conn, "SHOW application_name")[0][0],
        "from_startup"
    );
    assert!(
        db::run(
            &mut conn,
            "CREATE TABLE nope(x int)",
            Limits::default(),
            false
        )
        .is_err(),
        "read-only must reject writes"
    );
    // Object filter and "all schemas".
    let mut all = source(Kind::Postgres, 15500, "postgres", "test", "");
    all.all_schemas = true;
    all.object_filter = "pg_*".into();
    let mut conn = db::open(&all).expect("open");
    let tables = db::schema(&mut conn, &all).expect("schema");
    assert!(tables.iter().all(|t| t.label.starts_with("pg_")) || tables.is_empty());
}
