package events

import (
	"encoding/json"
	"sync"
	"testing"
	"time"
)

func receive(t *testing.T, ch chan []byte) Event {
	t.Helper()
	select {
	case b := <-ch:
		var e Event
		if err := json.Unmarshal(b, &e); err != nil {
			t.Fatalf("not JSON: %q", b)
		}
		return e
	case <-time.After(2 * time.Second):
		t.Fatal("nothing arrived")
		return Event{}
	}
}

func empty(t *testing.T, ch chan []byte) {
	t.Helper()
	select {
	case b := <-ch:
		t.Fatalf("unexpected event %q", b)
	default:
	}
}

func TestSubscribePublish(t *testing.T) {
	h := NewHub()
	a, stopA := h.Subscribe("ws-1")
	b, stopB := h.Subscribe("ws-1")
	other, stopOther := h.Subscribe("ws-2")
	defer stopA()
	defer stopB()
	defer stopOther()

	h.Publish("ws-1", Event{Type: "mock.call", Data: map[string]any{"path": "/v1/users"}})

	for _, ch := range []chan []byte{a, b} {
		e := receive(t, ch)
		if e.Type != "mock.call" || e.Data.(map[string]any)["path"] != "/v1/users" {
			t.Errorf("got %+v", e)
		}
	}
	empty(t, other) // another workspace hears nothing
}

func TestPublishWithoutSubscribers(t *testing.T) {
	NewHub().Publish("nobody", Event{Type: "x"}) // must not panic or block
}

func TestPublishSkipsWhatCannotBeEncoded(t *testing.T) {
	h := NewHub()
	ch, stop := h.Subscribe("ws")
	defer stop()
	h.Publish("ws", Event{Type: "bad", Data: make(chan int)})
	empty(t, ch)
}

func TestUnsubscribe(t *testing.T) {
	h := NewHub()
	a, stopA := h.Subscribe("ws")
	b, stopB := h.Subscribe("ws")
	defer stopB()

	stopA()
	stopA() // a second call is harmless
	h.Publish("ws", Event{Type: "after"})

	empty(t, a)
	if e := receive(t, b); e.Type != "after" {
		t.Errorf("got %+v", e)
	}
	if n := len(h.subs["ws"]); n != 1 {
		t.Errorf("%d subscribers left, want 1", n)
	}
}

func TestSlowSubscriberDoesNotBlockOthers(t *testing.T) {
	h := NewHub()
	slow, stopSlow := h.Subscribe("ws") // never read
	defer stopSlow()
	fast, stopFast := h.Subscribe("ws")
	defer stopFast()

	const n = 200 // far more than the slow subscriber's buffer
	got := make(chan int, 1)
	go func() {
		count := 0
		for range fast {
			count++
			if count == n {
				break
			}
		}
		got <- count
	}()

	done := make(chan struct{})
	go func() {
		for i := 0; i < n; i++ {
			h.Publish("ws", Event{Type: "tick", Data: i})
			// Leave the fast reader time to drain: this test is about the
			// slow one, so the fast one must never be the full one.
			for len(fast) == cap(fast) {
				time.Sleep(time.Millisecond)
			}
		}
		close(done)
	}()
	select {
	case <-done:
	case <-time.After(5 * time.Second):
		t.Fatal("Publish blocked on the slow subscriber")
	}
	select {
	case count := <-got:
		if count != n {
			t.Errorf("fast subscriber got %d of %d", count, n)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("the fast subscriber did not get every event")
	}
	if len(slow) != cap(slow) {
		t.Errorf("slow subscriber holds %d events, want its full buffer of %d (the rest dropped)", len(slow), cap(slow))
	}
}

func TestConcurrentUse(t *testing.T) {
	h := NewHub()
	var wg sync.WaitGroup
	for i := 0; i < 8; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for j := 0; j < 100; j++ {
				ch, stop := h.Subscribe("ws")
				h.Publish("ws", Event{Type: "x", Data: j})
				select {
				case <-ch:
				default:
				}
				stop()
			}
		}()
	}
	wg.Wait()
	if n := len(h.subs["ws"]); n != 0 {
		t.Errorf("%d subscribers left, want 0", n)
	}
}
