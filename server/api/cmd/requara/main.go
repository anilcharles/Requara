// Command requara runs the Requara backend: JSON API, sign-in (OIDC, GitHub,
// SAML, email links), the admin API and SCIM, request runner, mock servers
// and background jobs.
package main

import (
	"context"
	"errors"
	"log/slog"
	"net/http"
	"os"
	"os/signal"
	"syscall"
	"time"

	"github.com/anilcharles/requara/server/api/internal/api"
	"github.com/anilcharles/requara/server/api/internal/auth"
	"github.com/anilcharles/requara/server/api/internal/config"
	"github.com/anilcharles/requara/server/api/internal/db"
	"github.com/anilcharles/requara/server/api/internal/jobs"
	"github.com/anilcharles/requara/server/api/internal/seed"
	"github.com/anilcharles/requara/server/api/internal/storage"
)

func main() {
	slog.SetDefault(slog.New(slog.NewTextHandler(os.Stdout, &slog.HandlerOptions{Level: slog.LevelInfo})))
	if err := run(); err != nil {
		slog.Error("requara stopped", "err", err)
		os.Exit(1)
	}
}

func run() error {
	sigc := make(chan os.Signal, 1)
	signal.Notify(sigc, os.Interrupt, syscall.SIGTERM)
	defer signal.Stop(sigc)
	ctx, stop := cancelOnSignal(context.Background(), sigc)
	defer stop()

	cfg, baoClient, err := config.Load(ctx)
	if err != nil {
		return err
	}
	slog.Info("secrets loaded from OpenBao", "env", cfg.Env)

	backup, err := db.NewBackup(cfg.BackupMethod, cfg.BackupDir, cfg.BackupKeep, cfg.BackupS3, cfg.BackupSFTP)
	if err != nil {
		return err
	}
	pool, err := db.Start(ctx, cfg.DatabaseURL, backup)
	if err != nil {
		return err
	}
	defer pool.Close()

	s3, err := storage.New(ctx, cfg.S3Endpoint, cfg.S3AccessKey, cfg.S3SecretKey, cfg.S3Bucket, false)
	if err != nil {
		return err
	}
	jobClient, err := jobs.Start(ctx, pool, cfg.SMTPAddr, cfg.SMTPFrom)
	if err != nil {
		return err
	}
	signin, err := auth.New(ctx, cfg.Providers, cfg.FrontendURL, cfg.SessionKey, api.StateStore{DB: pool})
	if err != nil {
		return err
	}
	if err := api.SyncAdmins(ctx, pool, cfg); err != nil {
		return err
	}
	// The demo workspace is for development only: an install
	// (REQUARA_ENV=prod, as the Helm chart and the compose bundle set it)
	// starts empty.
	if cfg.Env == "dev" {
		if err := seed.Run(ctx, pool, baoClient, cfg.PublicURL, cfg.Admins, api.SyncRequests); err != nil {
			return err
		}
		if err := seed.Invite(ctx, pool, cfg.DemoInvites); err != nil {
			return err
		}
	}

	app := api.New(cfg, pool, baoClient, signin, s3, jobClient)
	srv := app.HTTPServer(cfg.Addr)
	// Every minute: run the monitors that are due.
	go every(ctx, time.Minute, app.RunDueMonitors)
	// Daily: drop audit events past REQUARA_AUDIT_RETENTION_DAYS and expired sign-in state.
	go func() {
		app.Prune(ctx)
		every(ctx, 24*time.Hour, app.Prune)
	}()
	errc := make(chan error, 1)
	go func() {
		slog.Info("requara listening", "addr", cfg.Addr, "app", cfg.FrontendURL)
		errc <- srv.ListenAndServe()
	}()
	select {
	case err := <-errc:
		if !errors.Is(err, http.ErrServerClosed) {
			return err
		}
	case <-ctx.Done():
		// Without this line a stopped server's log just ends on its last request.
		if sig, ok := caughtSignal(ctx); ok {
			slog.Info("requara shutting down", "signal", sig)
		}
	}
	shutdown, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	_ = srv.Shutdown(shutdown)
	return jobClient.Stop(shutdown)
}

// signalCause is why a context from cancelOnSignal was cancelled.
type signalCause struct{ sig os.Signal }

func (c signalCause) Error() string { return "signal: " + c.sig.String() }

// cancelOnSignal returns a context that is cancelled by the first signal on
// sigc, and remembers which signal it was (see caughtSignal). Unlike
// signal.NotifyContext, which forgets it.
func cancelOnSignal(parent context.Context, sigc <-chan os.Signal) (context.Context, context.CancelFunc) {
	ctx, cancel := context.WithCancelCause(parent)
	go func() {
		select {
		case sig := <-sigc:
			cancel(signalCause{sig})
		case <-ctx.Done():
		}
	}()
	return ctx, func() { cancel(nil) }
}

// caughtSignal names the signal that cancelled ctx ("interrupt",
// "terminated"); ok is false when ctx was not cancelled by a signal.
func caughtSignal(ctx context.Context) (name string, ok bool) {
	var c signalCause
	if !errors.As(context.Cause(ctx), &c) {
		return "", false
	}
	return c.sig.String(), true
}

// every calls fn once per interval until ctx is done.
func every(ctx context.Context, interval time.Duration, fn func(context.Context)) {
	t := time.NewTicker(interval)
	defer t.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-t.C:
			fn(ctx)
		}
	}
}
