//! Schema migrations, run the way the Go server runs them (goose v3.30.2): the
//! same SQL files, split into statements by goose's parser, each file applied in
//! its own transaction (unless it says "-- +goose NO TRANSACTION"), recorded in
//! the goose_db_version table, so an install moves between the two servers with
//! no step in between. Only the Up direction runs.

use std::collections::BTreeSet;

use anyhow::{Context, Result, bail};
use sqlx::{Acquire, AssertSqlSafe, PgConnection, PgPool};

include!(concat!(env!("OUT_DIR"), "/migrations.rs"));

/// One migration: its goose version (the number before the first "_" of the file
/// name) and the statements of its Up section, as goose splits them.
#[derive(Debug, Clone, PartialEq)]
pub struct Migration {
    pub version: i64,
    pub name: String,
    pub statements: Vec<String>,
    /// False for "-- +goose NO TRANSACTION".
    pub use_tx: bool,
}

/// The migrations compiled into this binary, sorted by version. Two files with
/// the same version are refused, as goose refuses them.
pub fn embedded() -> Result<Vec<Migration>> {
    let mut all: Vec<Migration> = MIGRATIONS
        .iter()
        .map(|(name, text)| parse(name, text))
        .collect::<Result<_>>()?;
    all.sort_by_key(|m| m.version);
    for w in all.windows(2) {
        if w[0].version == w[1].version {
            bail!(
                "duplicate version {} detected:\n{}\n{}",
                w[0].version,
                w[0].name,
                w[1].name
            );
        }
    }
    Ok(all)
}

/// The newest migration version in the binary (0 when there are none).
pub fn latest_version(migrations: &[Migration]) -> i64 {
    migrations.iter().map(|m| m.version).max().unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Annotation {
    Up,
    Down,
    StatementBegin,
    StatementEnd,
    NoTransaction,
    EnvsubOn,
    EnvsubOff,
}

const ANNOTATIONS: &[(&str, Annotation)] = &[
    ("Up", Annotation::Up),
    ("Down", Annotation::Down),
    ("StatementBegin", Annotation::StatementBegin),
    ("StatementEnd", Annotation::StatementEnd),
    ("NO TRANSACTION", Annotation::NoTransaction),
    ("ENVSUB ON", Annotation::EnvsubOn),
    ("ENVSUB OFF", Annotation::EnvsubOff),
];

/// goose's extractAnnotation: "-- +goose <name>", the name matched without
/// regard to case; anything else is an error.
fn annotation(line: &str) -> Result<Annotation> {
    if line.starts_with(' ') || line.starts_with('\t') {
        bail!("{line:?} contains leading whitespace: invalid annotation");
    }
    let cmd = line.replace("--", "").replacen("+goose", "", 1);
    if cmd.contains("+goose") {
        bail!("{cmd:?} contains multiple '+goose' annotations: invalid annotation");
    }
    let cmd = cmd.trim();
    if cmd.is_empty() {
        bail!("empty annotation");
    }
    ANNOTATIONS
        .iter()
        .find(|(name, _)| name.to_lowercase() == cmd.to_lowercase())
        .map(|(_, a)| *a)
        .with_context(|| format!("{cmd:?} not supported: invalid annotation"))
}

/// goose's endsWithSemicolon: the last word before a "--" ends with ";".
fn ends_with_semicolon(line: &str) -> bool {
    let mut prev = "";
    for word in line.split_whitespace() {
        if word.starts_with("--") {
            break;
        }
        prev = word;
    }
    prev.ends_with(';')
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum State {
    Start,
    Up,
    BeginUp,
    EndUp,
    Down,
    BeginDown,
    EndDown,
}

/// Reads one migration file with goose v3.30.2's parser (internal/sqlparser),
/// Up direction: the same statements, the same errors. "-- +goose ENVSUB ON" is
/// refused: no migration uses it and the Rust server does not expand variables.
pub fn parse(name: &str, text: &str) -> Result<Migration> {
    let head = name.split('_').next().unwrap_or_default();
    let version: i64 = head
        .parse()
        .ok()
        .filter(|v| *v >= 1)
        .with_context(|| format!("migration {name}: no version number"))?;
    let (statements, use_tx) = parse_up(text).with_context(|| format!("migration {name}"))?;
    Ok(Migration {
        version,
        name: name.to_string(),
        statements,
        use_tx,
    })
}

fn parse_up(text: &str) -> Result<(Vec<String>, bool)> {
    use State::*;
    let mut state = Start;
    let mut use_tx = true;
    let mut stmts = Vec::new();
    let mut buf = String::new();
    let unfinished = |state: State, buf: &str| {
        anyhow::anyhow!(
            "failed to parse migration: state {}, direction: up: unexpected unfinished SQL query: {:?}: missing semicolon?",
            state as u8,
            buf.trim()
        )
    };
    // bufio.Scanner lines: split on \n, a trailing \r dropped.
    for line in text.lines() {
        if state == Start && line.trim().is_empty() {
            continue;
        }
        if line.trim().starts_with("--") && line.contains("+goose") {
            let a = annotation(line)
                .with_context(|| format!("failed to parse annotation line {line:?}"))?;
            match a {
                Annotation::Up => {
                    if state != Start {
                        bail!(
                            "duplicate '-- +goose Up' annotations; stateMachine={}",
                            state as u8
                        );
                    }
                    state = Up;
                    continue;
                }
                Annotation::Down => {
                    if !matches!(state, Up | EndUp) {
                        bail!(
                            "must start with '-- +goose Up' annotation, stateMachine={}",
                            state as u8
                        );
                    }
                    if !buf.trim().is_empty() {
                        return Err(unfinished(state, &buf));
                    }
                    state = Down;
                    continue;
                }
                Annotation::StatementBegin => {
                    state = match state {
                        Up | EndUp => BeginUp,
                        Down | EndDown => BeginDown,
                        _ => bail!(
                            "'-- +goose StatementBegin' must be defined after '-- +goose Up' or '-- +goose Down' annotation, stateMachine={}",
                            state as u8
                        ),
                    };
                    continue;
                }
                Annotation::StatementEnd => {
                    // Not `continue`: the line ends the statement below.
                    state = match state {
                        BeginUp => EndUp,
                        BeginDown => EndDown,
                        _ => bail!(
                            "'-- +goose StatementEnd' must be defined after '-- +goose StatementBegin'"
                        ),
                    };
                }
                Annotation::NoTransaction => {
                    use_tx = false;
                    continue;
                }
                Annotation::EnvsubOn => {
                    bail!("\"-- +goose ENVSUB ON\" is not supported by the Rust server")
                }
                Annotation::EnvsubOff => continue,
            }
        }
        // Comments and empty lines before a statement are dropped.
        if buf.is_empty() && (line.trim().starts_with("--") || line.is_empty()) {
            continue;
        }
        if !matches!(state, EndUp | EndDown) {
            buf.push_str(line);
            buf.push('\n');
        }
        match state {
            Up | BeginUp | EndUp => {}
            Down | BeginDown | EndDown => {
                buf.clear();
                continue;
            }
            Start => bail!(
                "failed to parse migration: unexpected state {} on line {line:?}",
                state as u8
            ),
        }
        match state {
            Up if ends_with_semicolon(line) => {
                stmts.push(buf.trim().to_string());
                buf.clear();
            }
            EndUp => {
                stmts.push(buf.trim().to_string());
                buf.clear();
                state = Up;
            }
            _ => {}
        }
    }
    match state {
        Start => bail!("failed to parse migration: must start with '-- +goose Up' annotation"),
        BeginUp | BeginDown => {
            bail!("failed to parse migration: missing '-- +goose StatementEnd' annotation")
        }
        _ => {}
    }
    if !buf.trim().is_empty() {
        return Err(unfinished(state, &buf));
    }
    Ok((stmts, use_tx))
}

/// The schema version the database reports (goose's max applied version). None
/// for a database that was never migrated, as in the Go server.
pub async fn schema_version(conn: &mut PgConnection) -> Result<Option<i64>> {
    if !table_exists(conn).await? {
        return Ok(None);
    }
    let v: Option<i64> =
        sqlx::query_scalar("SELECT max(version_id) FROM goose_db_version WHERE is_applied")
            .fetch_one(&mut *conn)
            .await?;
    Ok(v.filter(|v| *v != 0))
}

/// Looked up by search_path, where the unqualified CREATE TABLE puts it, as goose does.
async fn table_exists(conn: &mut PgConnection) -> Result<bool> {
    Ok(
        sqlx::query_scalar("SELECT to_regclass('goose_db_version') IS NOT NULL")
            .fetch_one(&mut *conn)
            .await?,
    )
}

/// The version table exactly as goose v3.30.2 creates it for Postgres
/// (internal/dialects/postgres.go), with its version 0 row, in one transaction.
const CREATE_VERSION_TABLE: &str = "CREATE TABLE goose_db_version (
		id integer PRIMARY KEY GENERATED BY DEFAULT AS IDENTITY,
		version_id bigint NOT NULL,
		is_applied boolean NOT NULL,
		tstamp timestamp NOT NULL DEFAULT now()
	)";

const INSERT_VERSION: &str =
    "INSERT INTO goose_db_version (version_id, is_applied) VALUES ($1, $2)";

/// Applies every migration newer than the database's newest recorded version,
/// as goose.Up does. A migration older than that version and not recorded
/// (a "missing" one) stops it with goose's error. Running it again changes nothing.
pub async fn up(pool: &PgPool, migrations: &[Migration]) -> Result<()> {
    let mut conn = pool.acquire().await?;
    if !table_exists(&mut conn).await? {
        let mut tx = conn.begin().await?;
        sqlx::raw_sql(CREATE_VERSION_TABLE)
            .execute(&mut *tx)
            .await?;
        sqlx::query(INSERT_VERSION)
            .bind(0_i64)
            .bind(true)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
    }
    // goose lists every row, applied or not, for the max and the lookup.
    let in_db: BTreeSet<i64> =
        sqlx::query_scalar::<_, i64>("SELECT version_id FROM goose_db_version")
            .fetch_all(&mut *conn)
            .await?
            .into_iter()
            .collect();
    let db_max = in_db.last().copied().unwrap_or(0);
    let missing: Vec<&Migration> = migrations
        .iter()
        .filter(|m| !in_db.contains(&m.version) && m.version < db_max)
        .collect();
    if !missing.is_empty() {
        let list: Vec<String> = missing
            .iter()
            .map(|m| format!("version {}: {}", m.version, m.name))
            .collect();
        bail!(
            "migrate: error: found {} missing migrations before current version {db_max}:\n\t{}",
            missing.len(),
            list.join("\n\t")
        );
    }
    for m in migrations.iter().filter(|m| m.version > db_max) {
        apply(&mut conn, m)
            .await
            .with_context(|| format!("migrate {}", m.name))?;
        tracing::info!(migration = %m.name, "migrated");
    }
    Ok(())
}

async fn apply(conn: &mut PgConnection, m: &Migration) -> Result<()> {
    if m.use_tx {
        let mut tx = conn.begin().await?;
        for s in &m.statements {
            sqlx::raw_sql(AssertSqlSafe(s.as_str()))
                .execute(&mut *tx)
                .await
                .with_context(|| format!("failed to execute SQL query {s:?}"))?;
        }
        sqlx::query(INSERT_VERSION)
            .bind(m.version)
            .bind(true)
            .execute(&mut *tx)
            .await
            .context("failed to insert new goose version")?;
        tx.commit().await?;
        return Ok(());
    }
    for s in &m.statements {
        sqlx::raw_sql(AssertSqlSafe(s.as_str()))
            .execute(&mut *conn)
            .await
            .with_context(|| format!("failed to execute SQL query {s:?}"))?;
    }
    sqlx::query(INSERT_VERSION)
        .bind(m.version)
        .bind(true)
        .execute(&mut *conn)
        .await
        .context("failed to insert new goose version")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stmts(text: &str) -> Vec<String> {
        parse("00007_x.sql", text).unwrap().statements
    }

    #[test]
    fn embedded_migrations_are_the_go_ones() {
        let all = embedded().unwrap();
        assert_eq!(
            all.len(),
            7,
            "the six migrations of internal/db/migrations, then ours"
        );
        assert_eq!(all[0].version, 1);
        assert_eq!(all[0].name, "00001_init.sql");
        assert_eq!(latest_version(&all), 7);
        for w in all.windows(2) {
            assert!(w[0].version < w[1].version, "versions are increasing");
        }
        assert!(all.iter().all(|m| m.use_tx && !m.statements.is_empty()));
        assert!(
            all.iter()
                .flat_map(|m| &m.statements)
                .all(|s| !s.to_uppercase().starts_with("DROP TABLE")),
            "Down sections are not run"
        );
    }

    #[test]
    fn only_the_up_section_is_kept_one_statement_each() {
        let text = "-- +goose Up\n-- a comment\nCREATE TABLE a (id int);\n\nCREATE TABLE b (\n  id int\n); -- trailing\n\n-- +goose Down\nDROP TABLE a;\n";
        let m = parse("00007_add.sql", text).unwrap();
        assert_eq!(m.version, 7);
        assert!(m.use_tx);
        assert_eq!(
            m.statements,
            vec![
                "CREATE TABLE a (id int);",
                "CREATE TABLE b (\n  id int\n); -- trailing"
            ]
        );
    }

    #[test]
    fn annotations_match_without_regard_to_case_as_in_goose() {
        // A lowercase Down must end the Up section, never run the Down SQL.
        let text = "-- +goose up\nCREATE TABLE a (id int);\n-- +goose down\nDROP TABLE a;\n";
        assert_eq!(stmts(text), vec!["CREATE TABLE a (id int);"]);
        let m = parse(
            "00007_x.sql",
            "-- +goose Up\n-- +goose no transaction\nSELECT 1;\n",
        )
        .unwrap();
        assert!(!m.use_tx);
        assert_eq!(m.statements, vec!["SELECT 1;"]);
    }

    #[test]
    fn statement_blocks_keep_their_semicolons() {
        let text = "-- +goose Up\n-- +goose StatementBegin\nCREATE FUNCTION f() RETURNS int AS $$\nBEGIN\n  RETURN 1;\nEND;\n$$ LANGUAGE plpgsql;\n-- +goose StatementEnd\nSELECT 2;\n-- +goose Down\n-- +goose StatementBegin\nDROP FUNCTION f;\n-- +goose StatementEnd\n";
        assert_eq!(
            stmts(text),
            vec![
                "CREATE FUNCTION f() RETURNS int AS $$\nBEGIN\n  RETURN 1;\nEND;\n$$ LANGUAGE plpgsql;",
                "SELECT 2;"
            ]
        );
    }

    #[test]
    fn what_goose_refuses_is_refused() {
        let bad = [
            (
                "-- +goose Up\n-- +goose Sideways\nSELECT 1;\n",
                "unknown annotation",
            ),
            ("-- +goose Up\n  -- +goose Down\n", "leading whitespace"),
            ("-- +goose Up\n-- +goose\nSELECT 1;\n", "empty annotation"),
            ("-- +goose Up\n-- +goose Up\n", "duplicate Up"),
            ("-- +goose Down\nSELECT 1;\n", "Down before Up"),
            (
                "-- +goose Up\nSELECT 1\n-- +goose Down\n",
                "missing semicolon",
            ),
            ("-- +goose Up\nSELECT 1\n", "missing semicolon at the end"),
            (
                "-- +goose Up\n-- +goose StatementBegin\nSELECT 1;\n",
                "no StatementEnd",
            ),
            (
                "-- +goose Up\n-- +goose StatementEnd\n",
                "StatementEnd alone",
            ),
            (
                "-- +goose Up\n-- +goose ENVSUB ON\nSELECT '${X}';\n",
                "envsub is not ported",
            ),
            (
                "-- +goose Up\n-- +goose envsub on\nSELECT 1;\n",
                "envsub, lowercase",
            ),
            ("SELECT 1;\n", "no Up line"),
        ];
        for (text, why) in bad {
            assert!(parse("00008_x.sql", text).is_err(), "{why}");
        }
        assert!(parse("init.sql", "-- +goose Up\n").is_err(), "no version");
        assert!(parse("00000_x.sql", "-- +goose Up\n").is_err(), "version 0");
        assert_eq!(
            stmts("-- +goose Up\n-- +goose ENVSUB OFF\nSELECT 1;\n"),
            vec!["SELECT 1;"]
        );
    }

    #[test]
    fn version_table_is_the_goose_one() {
        assert!(
            CREATE_VERSION_TABLE
                .contains("id integer PRIMARY KEY GENERATED BY DEFAULT AS IDENTITY")
        );
        assert!(CREATE_VERSION_TABLE.contains("tstamp timestamp NOT NULL DEFAULT now()"));
    }
}
