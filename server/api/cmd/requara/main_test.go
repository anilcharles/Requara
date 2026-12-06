package main

import (
	"context"
	"os"
	"sync/atomic"
	"syscall"
	"testing"
	"time"
)

func TestEveryCallsUntilCancelled(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	var calls atomic.Int32
	third := make(chan struct{})
	done := make(chan struct{})
	go func() {
		every(ctx, 5*time.Millisecond, func(got context.Context) {
			if got != ctx {
				t.Error("fn did not get the loop's context")
			}
			if calls.Add(1) == 3 {
				close(third)
			}
		})
		close(done)
	}()
	select {
	case <-third:
	case <-time.After(5 * time.Second):
		t.Fatalf("fn ran %d times in 5 s at a 5 ms interval, want at least 3", calls.Load())
	}
	cancel()
	select {
	case <-done:
	case <-time.After(5 * time.Second):
		t.Fatal("the loop kept running after its context was cancelled")
	}
	after := calls.Load()
	time.Sleep(30 * time.Millisecond)
	if calls.Load() != after {
		t.Errorf("fn ran again after the loop returned: %d → %d", after, calls.Load())
	}
}

func TestEveryWithACancelledContextNeverCalls(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	done := make(chan struct{})
	var calls atomic.Int32
	go func() {
		// A long interval: only the cancelled context can end this.
		every(ctx, time.Hour, func(context.Context) { calls.Add(1) })
		close(done)
	}()
	select {
	case <-done:
	case <-time.After(5 * time.Second):
		t.Fatal("the loop did not return for a context that was already cancelled")
	}
	if calls.Load() != 0 {
		t.Errorf("fn ran %d times, want 0", calls.Load())
	}
}

func TestEveryDoesNotCallBeforeTheFirstInterval(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	var calls atomic.Int32
	done := make(chan struct{})
	go func() {
		every(ctx, time.Hour, func(context.Context) { calls.Add(1) })
		close(done)
	}()
	time.Sleep(30 * time.Millisecond)
	cancel()
	<-done
	if calls.Load() != 0 {
		t.Errorf("fn ran %d times before the first interval passed", calls.Load())
	}
}

// The signals are put on the channel by the test: no real OS signal is sent.
func TestCancelOnSignalNamesTheSignal(t *testing.T) {
	for _, tc := range []struct {
		sig  os.Signal
		want string
	}{
		{os.Interrupt, "interrupt"},
		{syscall.SIGTERM, "terminated"},
	} {
		sigc := make(chan os.Signal, 1)
		ctx, stop := cancelOnSignal(context.Background(), sigc)
		if name, ok := caughtSignal(ctx); ok {
			t.Errorf("%v: caughtSignal = %q before any signal", tc.sig, name)
		}
		sigc <- tc.sig
		select {
		case <-ctx.Done():
		case <-time.After(5 * time.Second):
			t.Fatalf("%v: the context was not cancelled", tc.sig)
		}
		if name, ok := caughtSignal(ctx); !ok || name != tc.want {
			t.Errorf("%v: caughtSignal = %q, %v; want %q, true", tc.sig, name, ok, tc.want)
		}
		stop()
	}
}

func TestCaughtSignalIsFalseWithoutASignal(t *testing.T) {
	// Stopped by its own stop function.
	ctx, stop := cancelOnSignal(context.Background(), make(chan os.Signal))
	stop()
	<-ctx.Done()
	if name, ok := caughtSignal(ctx); ok {
		t.Errorf("stopped without a signal: caughtSignal = %q, true", name)
	}
	// Stopped because its parent was cancelled.
	parent, cancel := context.WithCancel(context.Background())
	ctx, stop = cancelOnSignal(parent, make(chan os.Signal))
	defer stop()
	cancel()
	<-ctx.Done()
	if name, ok := caughtSignal(ctx); ok {
		t.Errorf("parent cancelled: caughtSignal = %q, true", name)
	}
	// A context that is still running.
	if name, ok := caughtSignal(context.Background()); ok {
		t.Errorf("running context: caughtSignal = %q, true", name)
	}
}
