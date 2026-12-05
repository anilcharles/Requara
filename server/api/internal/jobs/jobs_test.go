package jobs

import (
	"bufio"
	"context"
	"net"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/anilcharles/requara/server/api/internal/testdb"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
	"github.com/riverqueue/river"
)

// mail is one message the stand-in SMTP server took.
type mail struct{ from, to, data string }

// smtpServer speaks just enough SMTP for net/smtp.SendMail.
type smtpServer struct {
	addr string
	got  chan mail
}

func newSMTP(t *testing.T) *smtpServer {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	s := &smtpServer{addr: ln.Addr().String(), got: make(chan mail, 16)}
	var wg sync.WaitGroup
	t.Cleanup(func() { ln.Close(); wg.Wait() })
	wg.Add(1)
	go func() {
		defer wg.Done()
		for {
			conn, err := ln.Accept()
			if err != nil {
				return
			}
			wg.Add(1)
			go func() { defer wg.Done(); s.serve(conn) }()
		}
	}()
	return s
}

func (s *smtpServer) serve(conn net.Conn) {
	defer conn.Close()
	_ = conn.SetDeadline(time.Now().Add(10 * time.Second))
	r := bufio.NewReader(conn)
	say := func(line string) { _, _ = conn.Write([]byte(line + "\r\n")) }
	say("220 requara-test ESMTP")
	var m mail
	for {
		line, err := r.ReadString('\n')
		if err != nil {
			return
		}
		line = strings.TrimRight(line, "\r\n")
		switch cmd := strings.ToUpper(line); {
		case strings.HasPrefix(cmd, "EHLO"), strings.HasPrefix(cmd, "HELO"):
			say("250 requara-test")
		case strings.HasPrefix(cmd, "MAIL FROM:"):
			m.from = strings.Trim(line[len("MAIL FROM:"):], "<> ")
			say("250 ok")
		case strings.HasPrefix(cmd, "RCPT TO:"):
			m.to = strings.Trim(line[len("RCPT TO:"):], "<> ")
			say("250 ok")
		case cmd == "DATA":
			say("354 go ahead")
			var b strings.Builder
			for {
				l, err := r.ReadString('\n')
				if err != nil {
					return
				}
				if l == ".\r\n" {
					break
				}
				b.WriteString(l)
			}
			m.data = b.String()
			s.got <- m
			say("250 queued")
		case cmd == "QUIT":
			say("221 bye")
			return
		default:
			say("502 not implemented")
		}
	}
}

func (s *smtpServer) next(t *testing.T) mail {
	t.Helper()
	select {
	case m := <-s.got:
		return m
	case <-time.After(20 * time.Second):
		t.Fatal("no email arrived in 20 s")
		return mail{}
	}
}

func start(t *testing.T, pool *pgxpool.Pool, smtpAddr string) (*river.Client[pgx.Tx], context.CancelFunc) {
	t.Helper()
	ctx, cancel := context.WithCancel(context.Background())
	c, err := Start(ctx, pool, smtpAddr, "Requara <no-reply@requara.test>")
	if err != nil {
		cancel()
		t.Fatalf("Start: %v", err)
	}
	t.Cleanup(func() {
		cancel()
		select {
		case <-c.Stopped():
		case <-time.After(20 * time.Second):
			t.Error("the job client did not stop")
		}
	})
	return c, cancel
}

func TestKinds(t *testing.T) {
	// The names jobs are stored under; changing one strands queued jobs.
	if (EmailArgs{}).Kind() != "email" || (PublishedArgs{}).Kind() != "api_published" {
		t.Errorf("kinds: %q %q", EmailArgs{}.Kind(), PublishedArgs{}.Kind())
	}
}

func TestEmailJobIsSent(t *testing.T) {
	pool := testdb.Migrated(t)
	smtp := newSMTP(t)
	c, _ := start(t, pool, smtp.addr)

	if _, err := c.Insert(context.Background(), EmailArgs{To: "ada@example.test", Subject: "Hello", Body: "First line\nSecond line ✓"}, nil); err != nil {
		t.Fatal(err)
	}
	m := smtp.next(t)
	if m.from != "no-reply@requara.test" || m.to != "ada@example.test" {
		t.Errorf("envelope: from %q to %q", m.from, m.to)
	}
	for _, part := range []string{"From: Requara <no-reply@requara.test>\r\n", "To: ada@example.test\r\n", "Subject: Hello\r\n",
		"Content-Type: text/plain; charset=utf-8\r\n", "\r\n\r\nFirst line", "Second line ✓"} {
		if !strings.Contains(m.data, part) {
			t.Errorf("the message lacks %q:\n%s", part, m.data)
		}
	}
}

func TestPublishedJobEmailsMembersWhoWantIt(t *testing.T) {
	pool := testdb.Migrated(t)
	ctx := context.Background()
	var ws, other string
	if err := pool.QueryRow(ctx, `INSERT INTO workspaces (name, slug) VALUES ('Acme', 'acme') RETURNING id::text`).Scan(&ws); err != nil {
		t.Fatal(err)
	}
	if err := pool.QueryRow(ctx, `INSERT INTO workspaces (name, slug) VALUES ('Other', 'other') RETURNING id::text`).Scan(&other); err != nil {
		t.Fatal(err)
	}
	for _, u := range []struct{ id, prefs, ws string }{
		{"wants", `{}`, ws},                               // the default is on
		{"asked", `{"notifyPublished": true}`, ws},        // on
		{"optout", `{"notifyPublished": false}`, ws},      // off
		{"elsewhere", `{"notifyPublished": true}`, other}, // not a member
	} {
		if _, err := pool.Exec(ctx, `INSERT INTO users (id, username, email, name, prefs) VALUES ($1, $1, $1 || '@example.test', $1, $2::jsonb)`, u.id, u.prefs); err != nil {
			t.Fatal(err)
		}
		if _, err := pool.Exec(ctx, `INSERT INTO members (workspace_id, user_id, role) VALUES ($1, $2, 'editor')`, u.ws, u.id); err != nil {
			t.Fatal(err)
		}
	}
	smtp := newSMTP(t)
	c, _ := start(t, pool, smtp.addr)

	if _, err := c.Insert(ctx, PublishedArgs{WorkspaceID: ws, APIName: "Payments API", Version: "v2.5.0",
		Changes: []string{"Added capture", "New 402 response"}, DocsURL: "https://requara.test/docs/payments"}, nil); err != nil {
		t.Fatal(err)
	}
	got := map[string]mail{}
	for len(got) < 2 {
		m := smtp.next(t)
		got[m.to] = m
	}
	for _, to := range []string{"wants@example.test", "asked@example.test"} {
		m, ok := got[to]
		if !ok {
			t.Errorf("%s got no email; emails went to %v", to, keys(got))
			continue
		}
		for _, part := range []string{"Subject: Payments API v2.5.0 published", "Payments API v2.5.0 is live.", "- Added capture", "- New 402 response", "Docs: https://requara.test/docs/payments"} {
			if !strings.Contains(m.data, part) {
				t.Errorf("the email to %s lacks %q:\n%s", to, part, m.data)
			}
		}
	}
	// Nobody else: wait until every job is done, then look for a third email.
	waitForJobs(t, pool)
	select {
	case m := <-smtp.got:
		t.Errorf("an email went to %s, who opted out or is not a member", m.to)
	default:
	}
}

func keys(m map[string]mail) (out []string) {
	for k := range m {
		out = append(out, k)
	}
	return
}

// waitForJobs returns when no job is waiting or running.
func waitForJobs(t *testing.T, pool *pgxpool.Pool) {
	t.Helper()
	deadline := time.Now().Add(20 * time.Second)
	for time.Now().Before(deadline) {
		var open int
		if err := pool.QueryRow(context.Background(), `SELECT count(*) FROM river_job WHERE state NOT IN ('completed', 'discarded', 'cancelled')`).Scan(&open); err != nil {
			t.Fatal(err)
		}
		if open == 0 {
			return
		}
		time.Sleep(50 * time.Millisecond)
	}
	t.Fatal("jobs were still open after 20 s")
}

func TestEmailJobIsKeptWhenSMTPIsDown(t *testing.T) {
	pool := testdb.Migrated(t)
	// A port nothing listens on.
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	dead := ln.Addr().String()
	ln.Close()
	c, _ := start(t, pool, dead)

	res, err := c.Insert(context.Background(), EmailArgs{To: "ada@example.test", Subject: "s", Body: "b"}, nil)
	if err != nil {
		t.Fatal(err)
	}
	deadline := time.Now().Add(20 * time.Second)
	for {
		var state string
		var attempts, errs int
		if err := pool.QueryRow(context.Background(), `SELECT state::text, attempt, coalesce(array_length(errors, 1), 0) FROM river_job WHERE id = $1`, res.Job.ID).
			Scan(&state, &attempts, &errs); err != nil {
			t.Fatal(err)
		}
		if attempts >= 1 && errs >= 1 {
			if state != "retryable" && state != "available" {
				t.Errorf("after a failed send the job is %q, want it kept for a retry", state)
			}
			return
		}
		if time.Now().After(deadline) {
			t.Fatalf("the job was never tried: state %q, attempt %d", state, attempts)
		}
		time.Sleep(50 * time.Millisecond)
	}
}

func TestStartStopsWithItsContext(t *testing.T) {
	pool := testdb.Migrated(t)
	smtp := newSMTP(t)
	c, cancel := start(t, pool, smtp.addr)
	select {
	case <-c.Stopped():
		t.Fatal("the client stopped before its context was cancelled")
	case <-time.After(100 * time.Millisecond):
	}
	cancel()
	select {
	case <-c.Stopped():
	case <-time.After(20 * time.Second):
		t.Fatal("the client kept running after its context was cancelled")
	}
	// A job queued while nothing runs is kept, not lost: the next start sends it.
	if _, err := c.Insert(context.Background(), EmailArgs{To: "later@example.test", Subject: "s", Body: "b"}, nil); err != nil {
		t.Fatalf("insert after stop: %v", err)
	}
	select {
	case m := <-smtp.got:
		t.Fatalf("a stopped client sent mail to %s", m.to)
	case <-time.After(300 * time.Millisecond):
	}
	start(t, pool, smtp.addr)
	if m := smtp.next(t); m.to != "later@example.test" {
		t.Errorf("after restarting, mail went to %q", m.to)
	}
}

// This only guards against a hang: Start may refuse a cancelled context or
// start and stop at once, and both are fine. What it must not do is leave a
// client running.
func TestStartWithACancelledContext(t *testing.T) {
	pool := testdb.Migrated(t)
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	c, err := Start(ctx, pool, "127.0.0.1:1", "x@requara.test")
	if err != nil {
		return // refusing to start is fine
	}
	select {
	case <-c.Stopped():
	case <-time.After(20 * time.Second):
		t.Fatal("a client started with a cancelled context kept running")
	}
}

func TestStartNeedsTheSchema(t *testing.T) {
	pool := testdb.New(t) // not migrated: no river tables
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	c, err := Start(ctx, pool, "127.0.0.1:1", "x@requara.test")
	if err == nil {
		cancel()
		<-c.Stopped()
		t.Fatal("Start should fail on a database without the job tables")
	}
}
