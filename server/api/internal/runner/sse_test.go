package runner

import (
	"context"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

func TestServerSentEvents(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "text/event-stream; charset=utf-8")
		f := w.(http.Flusher)
		fmt.Fprint(w, ": comment, ignored\nretry: 1500\n\n")
		fmt.Fprint(w, "id: 1\ndata: {\"delta\":\"Hel\"}\n\n")
		f.Flush()
		fmt.Fprint(w, "event: token\ndata: line one\r\ndata: line two\r\n\r\n")
		f.Flush()
		if r.URL.Query().Get("open") == "" {
			fmt.Fprint(w, "data: [DONE]\n\n")
			return
		}
		<-r.Context().Done() // never closes on its own
	}))
	defer srv.Close()

	res := send(t, Spec{Method: "GET", URL: srv.URL}, nil)
	if res.Error != "" || res.StreamEnded != "closed" || len(res.Events) != 3 {
		t.Fatalf("err %q ended %q events %+v", res.Error, res.StreamEnded, res.Events)
	}
	e := res.Events
	if e[0].ID != "1" || e[0].Data != `{"delta":"Hel"}` || e[1].Event != "token" || e[1].Data != "line one\nline two" || e[1].ID != "1" || e[2].Data != "[DONE]" {
		t.Fatalf("events %+v", e)
	}

	// A stream that stays open ends at the timeout, with its events and no error.
	start := time.Now()
	res = send(t, Spec{Method: "GET", URL: srv.URL + "?open=1", Settings: Settings{TimeoutMs: 400}}, nil)
	if res.Error != "" || res.StreamEnded != "timeout" || len(res.Events) != 2 || res.Status != 200 {
		t.Fatalf("err %q ended %q events %d status %d", res.Error, res.StreamEnded, len(res.Events), res.Status)
	}
	if time.Since(start) > 3*time.Second {
		t.Fatal("the timeout should end the stream")
	}
}

// Bytes bufio reads ahead are not counted toward the limit: once parsed, a stream
// under the limit keeps every event, including those near the end of the limit.
func TestSSEKeepsEventsWhenReadAheadIsNearTheLimit(t *testing.T) {
	const eventSize = 4096
	target := maxBody - 100 // the parsed events end this many bytes short of the limit
	var sb strings.Builder
	n := 0
	for target-sb.Len() >= 2*eventSize {
		sb.WriteString("data: " + strings.Repeat("d", eventSize-8) + "\n\n")
		n++
	}
	switch r := target - sb.Len(); {
	case r >= 9:
		sb.WriteString("data: " + strings.Repeat("d", r-8) + "\n\n")
		n++
	case r >= 3:
		sb.WriteString(":" + strings.Repeat("c", r-2) + "\n")
	default:
		sb.WriteString(strings.Repeat("\n", r))
	}
	// Comment lines after the events carry the stream past the limit.
	sb.WriteString(strings.Repeat(":"+strings.Repeat("p", 98)+"\n", 12))

	// Small reads, so the read-ahead grows in steps that do not line up with the limit.
	body := &smallReads{s: sb.String(), n: 1000}
	_, events, ended, err := readEvents(context.Background(), body, time.Now())
	if err != nil {
		t.Fatal(err)
	}
	if ended != "limit" || len(events) != n {
		t.Fatalf("ended %q with %d events, want limit with %d", ended, len(events), n)
	}
}

// smallReads returns its text n bytes at a time.
type smallReads struct {
	s string
	n int
}

func (r *smallReads) Read(p []byte) (int, error) {
	if r.s == "" {
		return 0, io.EOF
	}
	k := min(len(p), r.n, len(r.s))
	copy(p, r.s[:k])
	r.s = r.s[k:]
	return k, nil
}
