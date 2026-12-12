//! The job client against a real Postgres and a stand-in SMTP server (the Rust side of
//! internal/jobs/jobs_test.go). These need REQUARA_TEST_DATABASE_URL (a URL of a role that
//! may CREATE DATABASE); each test makes its own throwaway database and drops it. Without
//! the variable they print a skip and pass.

use std::time::Duration;

use requara_server::{
    db,
    jobs::{self, EmailArgs, PublishedArgs, Smtp, queue},
    migrate,
};
use sqlx::{Connection, PgConnection, PgPool};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    sync::mpsc,
};

const FROM: &str = "Requara <no-reply@requara.test>";

/// A fresh, empty database on the test server, and its URL. None when no test server is set.
async fn fresh_db(name: &str) -> Option<(String, String)> {
    let base = std::env::var("REQUARA_TEST_DATABASE_URL").ok()?;
    let db_name = format!("requara_rs_jobs_{name}_{}", std::process::id());
    let mut admin_url = url::Url::parse(&base).expect("REQUARA_TEST_DATABASE_URL");
    admin_url.set_path("/postgres");
    let mut admin = PgConnection::connect(admin_url.as_str())
        .await
        .expect("connect to postgres");
    for sql in [
        format!("DROP DATABASE IF EXISTS \"{db_name}\" WITH (FORCE)"),
        format!("CREATE DATABASE \"{db_name}\""),
    ] {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&mut admin)
            .await
            .unwrap();
    }
    let _ = admin.close().await;
    let mut url = url::Url::parse(&base).unwrap();
    url.set_path(&format!("/{db_name}"));
    Some((url.to_string(), db_name))
}

async fn drop_db(db_name: &str) {
    let base = std::env::var("REQUARA_TEST_DATABASE_URL").unwrap();
    let mut admin_url = url::Url::parse(&base).unwrap();
    admin_url.set_path("/postgres");
    let mut admin = PgConnection::connect(admin_url.as_str()).await.unwrap();
    let _ = sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP DATABASE IF EXISTS \"{db_name}\" WITH (FORCE)"
    )))
    .execute(&mut admin)
    .await;
    let _ = admin.close().await;
}

/// A database with Requara's tables and River's, as the Go server leaves it.
async fn migrated(name: &str) -> Option<(PgPool, String, String)> {
    let (url, db_name) = fresh_db(name).await?;
    // db::start also runs River's migrations, as the Go server's start-up does.
    let pool = db::start(&url, None).await.unwrap();
    Some((pool, url, db_name))
}

#[derive(Debug)]
struct Mail {
    from: String,
    to: String,
    data: String,
}

/// A stand-in SMTP server on a free port: it speaks what the client needs and reports each
/// message it takes.
async fn smtp_server() -> (String, mpsc::UnboundedReceiver<Mail>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let tx = tx.clone();
            tokio::spawn(async move { serve_smtp(stream, tx).await });
        }
    });
    (addr, rx)
}

async fn serve_smtp(stream: tokio::net::TcpStream, tx: mpsc::UnboundedSender<Mail>) {
    let (rd, mut wr) = stream.into_split();
    let mut lines = BufReader::new(rd).lines();
    let _ = wr.write_all(b"220 requara-test ESMTP\r\n").await;
    let mut mail = Mail {
        from: String::new(),
        to: String::new(),
        data: String::new(),
    };
    while let Ok(Some(line)) = lines.next_line().await {
        let upper = line.to_ascii_uppercase();
        let reply: &[u8] = if upper.starts_with("EHLO") || upper.starts_with("HELO") {
            b"250 requara-test\r\n"
        } else if upper.starts_with("MAIL FROM:") {
            mail.from = line["MAIL FROM:".len()..]
                .trim()
                .trim_matches(|c| c == '<' || c == '>')
                .to_string();
            b"250 ok\r\n"
        } else if upper.starts_with("RCPT TO:") {
            mail.to = line["RCPT TO:".len()..]
                .trim()
                .trim_matches(|c| c == '<' || c == '>')
                .to_string();
            b"250 ok\r\n"
        } else if upper == "DATA" {
            let _ = wr.write_all(b"354 go ahead\r\n").await;
            loop {
                match lines.next_line().await {
                    Ok(Some(l)) if l == "." => break,
                    Ok(Some(l)) => {
                        mail.data.push_str(&l);
                        mail.data.push_str("\r\n");
                    }
                    _ => return,
                }
            }
            let _ = tx.send(std::mem::replace(
                &mut mail,
                Mail {
                    from: String::new(),
                    to: String::new(),
                    data: String::new(),
                },
            ));
            b"250 queued\r\n"
        } else if upper == "QUIT" {
            let _ = wr.write_all(b"221 bye\r\n").await;
            return;
        } else {
            b"502 not implemented\r\n"
        };
        if wr.write_all(reply).await.is_err() {
            return;
        }
    }
}

async fn next_mail(rx: &mut mpsc::UnboundedReceiver<Mail>) -> Mail {
    tokio::time::timeout(Duration::from_secs(20), rx.recv())
        .await
        .expect("no email arrived in 20 s")
        .expect("smtp server stopped")
}

async fn wait_for_jobs(pool: &PgPool) {
    for _ in 0..400 {
        let open: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM river_job WHERE state NOT IN ('completed', 'discarded', 'cancelled')",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        if open == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("jobs were still open after 20 s");
}

#[tokio::test]
async fn email_job_is_sent() {
    let Some((pool, _url, db_name)) = migrated("email").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let (smtp_addr, mut mails) = smtp_server().await;
    let client = jobs::start(
        pool.clone(),
        Smtp {
            addr: smtp_addr,
            from: FROM.into(),
        },
    )
    .await
    .unwrap();

    queue::insert(
        &pool,
        jobs::args::KIND_EMAIL,
        &EmailArgs {
            to: "ada@example.test".into(),
            subject: "Hello".into(),
            body: "First line\nSecond line ✓".into(),
        },
    )
    .await
    .unwrap();
    let m = next_mail(&mut mails).await;
    assert_eq!(m.from, "no-reply@requara.test");
    assert_eq!(m.to, "ada@example.test");
    for part in [
        "From: Requara <no-reply@requara.test>\r\n",
        "To: ada@example.test\r\n",
        "Subject: Hello\r\n",
        "Content-Type: text/plain; charset=utf-8\r\n",
        "\r\n\r\nFirst line",
        "Second line ✓",
    ] {
        assert!(
            m.data.contains(part),
            "the message lacks {part:?}:\n{}",
            m.data
        );
    }
    client.stop().await;
    pool.close().await;
    drop_db(&db_name).await;
}

#[tokio::test]
async fn published_job_emails_members_who_want_it() {
    let Some((pool, _url, db_name)) = migrated("published").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let ws: String = sqlx::query_scalar(
        "INSERT INTO workspaces (name, slug) VALUES ('Acme', 'acme') RETURNING id::text",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let other: String = sqlx::query_scalar(
        "INSERT INTO workspaces (name, slug) VALUES ('Other', 'other') RETURNING id::text",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    for (id, prefs, ws_id) in [
        ("wants", "{}", &ws),                                  // the default is on
        ("asked", r#"{"notifyPublished": true}"#, &ws),        // on
        ("optout", r#"{"notifyPublished": false}"#, &ws),      // off
        ("elsewhere", r#"{"notifyPublished": true}"#, &other), // not a member
    ] {
        sqlx::query("INSERT INTO users (id, username, email, name, prefs) VALUES ($1, $1, $1 || '@example.test', $1, $2::jsonb)")
            .bind(id).bind(prefs).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO members (workspace_id, user_id, role) VALUES ($1::text::uuid, $2, 'editor')")
            .bind(ws_id).bind(id).execute(&pool).await.unwrap();
    }
    let (smtp_addr, mut mails) = smtp_server().await;
    let client = jobs::start(
        pool.clone(),
        Smtp {
            addr: smtp_addr,
            from: FROM.into(),
        },
    )
    .await
    .unwrap();

    queue::insert(
        &pool,
        jobs::args::KIND_PUBLISHED,
        &PublishedArgs {
            workspace_id: ws.clone(),
            api_name: "Payments API".into(),
            version: "v2.5.0".into(),
            changes: Some(vec!["Added capture".into(), "New 402 response".into()]),
            docs_url: "https://requara.test/docs/payments".into(),
        },
    )
    .await
    .unwrap();

    let mut got = std::collections::HashMap::new();
    while got.len() < 2 {
        let m = next_mail(&mut mails).await;
        got.insert(m.to.clone(), m);
    }
    for to in ["wants@example.test", "asked@example.test"] {
        let m = got.get(to).unwrap_or_else(|| panic!("{to} got no email"));
        for part in [
            "Subject: Payments API v2.5.0 published",
            "Payments API v2.5.0 is live.",
            "- Added capture",
            "- New 402 response",
            "Docs: https://requara.test/docs/payments",
        ] {
            assert!(
                m.data.contains(part),
                "the email to {to} lacks {part:?}:\n{}",
                m.data
            );
        }
    }
    // Nobody else: once every job is done, no third email is waiting.
    wait_for_jobs(&pool).await;
    assert!(
        mails.try_recv().is_err(),
        "an email went to someone who opted out or is not a member"
    );
    client.stop().await;
    pool.close().await;
    drop_db(&db_name).await;
}

#[tokio::test]
async fn email_job_is_kept_when_smtp_is_down() {
    let Some((pool, _url, db_name)) = migrated("smtpdown").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    // A port nothing listens on.
    let dead = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().to_string()
    };
    let client = jobs::start(
        pool.clone(),
        Smtp {
            addr: dead,
            from: FROM.into(),
        },
    )
    .await
    .unwrap();
    let id = queue::insert(
        &pool,
        jobs::args::KIND_EMAIL,
        &EmailArgs {
            to: "ada@example.test".into(),
            subject: "s".into(),
            body: "b".into(),
        },
    )
    .await
    .unwrap();

    let mut tried = false;
    for _ in 0..400 {
        let (state, attempt, errors): (String, i16, i32) = sqlx::query_as(
            "SELECT state::text, attempt, coalesce(array_length(errors, 1), 0) FROM river_job WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
        if attempt >= 1 && errors >= 1 {
            assert!(
                state == "retryable" || state == "available",
                "after a failed send the job is {state:?}, want it kept for a retry"
            );
            tried = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(tried, "the job was never tried");
    client.stop().await;
    pool.close().await;
    drop_db(&db_name).await;
}

#[tokio::test]
async fn client_stops_and_a_later_start_sends_what_was_queued() {
    let Some((pool, _url, db_name)) = migrated("restart").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let (smtp_addr, mut mails) = smtp_server().await;
    let smtp = Smtp {
        addr: smtp_addr,
        from: FROM.into(),
    };
    let client = jobs::start(pool.clone(), smtp.clone()).await.unwrap();
    tokio::time::timeout(Duration::from_secs(20), client.stop())
        .await
        .expect("the client did not stop");

    // A job queued while nothing runs is kept, not lost.
    queue::insert(
        &pool,
        jobs::args::KIND_EMAIL,
        &EmailArgs {
            to: "later@example.test".into(),
            subject: "s".into(),
            body: "b".into(),
        },
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(mails.try_recv().is_err(), "a stopped client sent mail");

    let client = jobs::start(pool.clone(), smtp).await.unwrap();
    assert_eq!(next_mail(&mut mails).await.to, "later@example.test");
    client.stop().await;
    pool.close().await;
    drop_db(&db_name).await;
}

#[tokio::test]
async fn start_needs_the_river_tables() {
    let Some((url, db_name)) = fresh_db("noschema").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    // Requara's goose tables only: no River tables.
    migrate::up(&pool, &migrate::embedded().unwrap())
        .await
        .unwrap();
    let err = jobs::start(
        pool.clone(),
        Smtp {
            addr: "127.0.0.1:1".into(),
            from: FROM.into(),
        },
    )
    .await
    .err()
    .expect("start should fail without the job tables");
    assert!(err.to_string().contains("river_job"), "{err}");
    pool.close().await;
    drop_db(&db_name).await;
}

#[tokio::test]
async fn river_migrations_are_recorded_once() {
    let Some((pool, _url, db_name)) = migrated("riverrec").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    requara_server::river::migrate(&pool).await.unwrap();
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM river_migration")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 8, "each River migration is recorded once");
    pool.close().await;
    drop_db(&db_name).await;
}

#[tokio::test]
async fn stuck_jobs_are_taken_back_and_old_finished_ones_cleaned() {
    let Some((pool, _url, db_name)) = migrated("rescue").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let args = EmailArgs {
        to: "ada@example.test".into(),
        subject: "s".into(),
        body: "b".into(),
    };
    let stuck = queue::insert(&pool, jobs::args::KIND_EMAIL, &args)
        .await
        .unwrap();
    sqlx::query("UPDATE river_job SET state = 'running', attempt = 1, attempted_at = now() - interval '2 hours' WHERE id = $1")
        .bind(stuck)
        .execute(&pool)
        .await
        .unwrap();
    let taken = queue::rescue_stuck(&pool, queue::STUCK_AFTER)
        .await
        .unwrap();
    assert_eq!(taken, 1);
    let state: String = sqlx::query_scalar("SELECT state::text FROM river_job WHERE id = $1")
        .bind(stuck)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(state, "retryable");

    let old = queue::insert(&pool, jobs::args::KIND_EMAIL, &args)
        .await
        .unwrap();
    sqlx::query("UPDATE river_job SET state = 'completed', finalized_at = now() - interval '2 days' WHERE id = $1")
        .bind(old)
        .execute(&pool)
        .await
        .unwrap();
    let fresh = queue::insert(&pool, jobs::args::KIND_EMAIL, &args)
        .await
        .unwrap();
    sqlx::query("UPDATE river_job SET state = 'completed', finalized_at = now() WHERE id = $1")
        .bind(fresh)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(queue::clean(&pool).await.unwrap(), 1);
    let left: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM river_job WHERE id IN ($1, $2) ORDER BY id")
            .bind(old)
            .bind(fresh)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        left,
        vec![fresh],
        "only the job finished two days ago is removed"
    );
    pool.close().await;
    drop_db(&db_name).await;
}

#[tokio::test]
async fn concurrent_river_migrations_both_finish() {
    let Some((url, db_name)) = fresh_db("concurrent").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let goose = PgPool::connect(&url).await.unwrap();
    migrate::up(&goose, &migrate::embedded().unwrap())
        .await
        .unwrap();
    goose.close().await;
    let p1 = PgPool::connect(&url).await.unwrap();
    let p2 = PgPool::connect(&url).await.unwrap();
    let (a, b) = tokio::join!(
        requara_server::river::migrate(&p1),
        requara_server::river::migrate(&p2)
    );
    a.unwrap();
    b.unwrap();
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM river_migration")
        .fetch_one(&p1)
        .await
        .unwrap();
    assert_eq!(n, 8);
    p1.close().await;
    p2.close().await;
    drop_db(&db_name).await;
}

/// Only the instance holding the maintenance lock rescues: while another one holds it, a
/// stuck job stays running, and the next maintenance run after the lock is released takes it back.
/// Inserts notify River's channel with River's payload, so Go and Rust can wake each other.
#[tokio::test]
async fn insert_notifies_rivers_channel_with_its_payload() {
    let Some((pool, url, db_name)) = migrated("notify").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let mut listener = sqlx::postgres::PgListener::connect(&url).await.unwrap();
    let schema: String = sqlx::query_scalar("SELECT current_schema()::text")
        .fetch_one(&pool)
        .await
        .unwrap();
    listener
        .listen(&format!("{schema}.river_insert"))
        .await
        .unwrap();
    queue::insert(
        &pool,
        jobs::args::KIND_EMAIL,
        &EmailArgs {
            to: "ada@example.test".into(),
            subject: "s".into(),
            body: "b".into(),
        },
    )
    .await
    .unwrap();
    let n = tokio::time::timeout(Duration::from_secs(5), listener.recv())
        .await
        .expect("a notification arrives")
        .unwrap();
    assert_eq!(n.payload(), r#"{"queue":"default"}"#);
    pool.close().await;
    drop_db(&db_name).await;
}

#[tokio::test]
async fn only_the_maintenance_leader_rescues_stuck_jobs() {
    let Some((pool, url, db_name)) = migrated("leader").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let args = EmailArgs {
        to: "ada@example.test".into(),
        subject: "s".into(),
        body: "b".into(),
    };
    let stuck = queue::insert(&pool, jobs::args::KIND_EMAIL, &args)
        .await
        .unwrap();
    sqlx::query("UPDATE river_job SET state = 'running', attempt = 1, attempted_at = now() - interval '2 hours' WHERE id = $1")
        .bind(stuck)
        .execute(&pool)
        .await
        .unwrap();

    // Another instance holds the leader lock.
    let mut other = PgConnection::connect(&url).await.unwrap();
    let held: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1)")
        .bind(queue::MAINTENANCE_LOCK)
        .fetch_one(&mut other)
        .await
        .unwrap();
    assert!(held);
    queue::maintain(&pool).await.unwrap();
    let state: String = sqlx::query_scalar("SELECT state::text FROM river_job WHERE id = $1")
        .bind(stuck)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(state, "running", "a follower must not rescue");

    sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(queue::MAINTENANCE_LOCK)
        .execute(&mut other)
        .await
        .unwrap();
    let _ = other.close().await;
    queue::maintain(&pool).await.unwrap();
    let state: String = sqlx::query_scalar("SELECT state::text FROM river_job WHERE id = $1")
        .bind(stuck)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(state, "retryable", "the leader rescues the stuck job");
    pool.close().await;
    drop_db(&db_name).await;
}

/// A worker that died mid-run leaves its job 'running'. The client takes it back and runs it
/// again. This simulates the dead worker by backdating attempted_at. It does not kill a
/// process, so a real crash is not covered by this test.
#[tokio::test]
async fn job_of_a_dead_worker_runs_again() {
    let Some((pool, _url, db_name)) = migrated("dead-worker").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let (smtp_addr, mut mails) = smtp_server().await;
    let id = queue::insert(
        &pool,
        jobs::args::KIND_EMAIL,
        &EmailArgs {
            to: "ada@example.test".into(),
            subject: "Again".into(),
            body: "b".into(),
        },
    )
    .await
    .unwrap();
    sqlx::query("UPDATE river_job SET state = 'running', attempt = 1, attempted_at = now() - interval '2 hours' WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    let client = jobs::start(
        pool.clone(),
        Smtp {
            addr: smtp_addr,
            from: FROM.into(),
        },
    )
    .await
    .unwrap();
    let m = next_mail(&mut mails).await;
    assert_eq!(m.to, "ada@example.test");
    client.stop().await;
    let state: String = sqlx::query_scalar("SELECT state::text FROM river_job WHERE id = $1")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(state, "completed");
    pool.close().await;
    drop_db(&db_name).await;
}

/// A stand-in SMTP server that accepts connections and never answers, so an email job stays
/// running until its connection is cut. The sockets are kept open for the life of the test.
async fn stalled_smtp_server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            held.push(stream);
        }
    });
    addr
}

/// The worker process for job_of_a_killed_worker_process_runs_again. It only runs when the
/// test binary is started by that test; in a normal run it returns at once.
#[tokio::test]
async fn crash_worker_child() {
    if std::env::var("REQUARA_TEST_CRASH_WORKER").is_err() {
        return;
    }
    let url = std::env::var("REQUARA_TEST_WORKER_DB").unwrap();
    let smtp = std::env::var("REQUARA_TEST_WORKER_SMTP").unwrap();
    let pool = PgPool::connect(&url).await.unwrap();
    let _client = jobs::start(
        pool,
        Smtp {
            addr: smtp,
            from: FROM.into(),
        },
    )
    .await
    .unwrap();
    // Run until the parent kills this process.
    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;
    }
}

/// A real worker process is killed while its job is running. The rescuer takes the job back
/// and a client in this process runs it again, so the mail is sent.
#[tokio::test]
async fn job_of_a_killed_worker_process_runs_again() {
    let Some((pool, url, db_name)) = migrated("crash").await else {
        eprintln!("skipped: REQUARA_TEST_DATABASE_URL is not set");
        return;
    };
    let stalled = stalled_smtp_server().await;
    let id = queue::insert(
        &pool,
        jobs::args::KIND_EMAIL,
        &EmailArgs {
            to: "ada@example.test".into(),
            subject: "After the crash".into(),
            body: "b".into(),
        },
    )
    .await
    .unwrap();

    let mut worker = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "crash_worker_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("REQUARA_TEST_CRASH_WORKER", "1")
        .env("REQUARA_TEST_WORKER_DB", &url)
        .env("REQUARA_TEST_WORKER_SMTP", &stalled)
        .spawn()
        .unwrap();
    // Wait until the worker has taken the job and is stuck in the send.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let state: String = sqlx::query_scalar("SELECT state::text FROM river_job WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
        if state == "running" {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the worker never took the job"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    worker.kill().unwrap();
    worker.wait().unwrap();

    // The worker is gone, so its job is still running. A zero rescue period takes it back now.
    let taken = queue::rescue_stuck(&pool, Duration::ZERO).await.unwrap();
    assert_eq!(taken, 1);

    let (smtp_addr, mut mails) = smtp_server().await;
    let client = jobs::start(
        pool.clone(),
        Smtp {
            addr: smtp_addr,
            from: FROM.into(),
        },
    )
    .await
    .unwrap();
    let m = next_mail(&mut mails).await;
    assert_eq!(m.to, "ada@example.test");
    client.stop().await;
    let state: String = sqlx::query_scalar("SELECT state::text FROM river_job WHERE id = $1")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(state, "completed");
    pool.close().await;
    drop_db(&db_name).await;
}
