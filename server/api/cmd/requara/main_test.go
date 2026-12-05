package main

import (
	"context"
	"sync/atomic"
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
