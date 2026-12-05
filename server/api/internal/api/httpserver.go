package api

import (
	"net/http"
	"time"
)

// Limits on how long a client may hold a connection.
//
//   - headerTimeout: the request line and headers.
//   - readTimeout: the whole request, headers and body. The largest bodies
//     the API accepts are 5 MB of JSON and a 10 MB file on the multipart
//     import. Ten minutes also covers the 16 MB cap that pull request #111
//     brings: that needs about 27 KB/s (220 kbit/s), slower than any link a
//     person would upload a file over. A body that stalls or trickles is
//     ended when the time is up.
//   - idleTimeout: a keep-alive connection waiting for its next request.
//     Browsers and the desktop app reconnect without noticing.
//
// The read limit ends once the body has arrived: net/http lifts it before
// the handler carries on, so a send with a long timeout and the mock-call
// stream (Server-Sent Events) are not cut short by it
// (TestLongResponseOutlivesTheReadTimeout). There is deliberately no
// WriteTimeout: it counts from the end of the request headers to the end of
// the response, and would cut exactly those two.
const (
	headerTimeout = 10 * time.Second
	readTimeout   = 10 * time.Minute
	idleTimeout   = 2 * time.Minute
)

// HTTPServer is the server for Routes, with the limits above.
func (s *Server) HTTPServer(addr string) *http.Server {
	return &http.Server{
		Addr:              addr,
		Handler:           s.Routes(),
		ReadHeaderTimeout: headerTimeout,
		ReadTimeout:       readTimeout,
		IdleTimeout:       idleTimeout,
	}
}
