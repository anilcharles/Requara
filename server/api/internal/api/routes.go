package api

import (
	"net/http"
	"reflect"
	"runtime"
	"sort"

	"github.com/anilcharles/requara/server/api/internal/config"
	"github.com/go-chi/chi/v5"
)

// Route is one route the router answers: its method, its pattern and the
// name of the Go function that handles it.
type Route struct {
	Method  string `json:"method"`
	Path    string `json:"path"`
	Handler string `json:"handler"`
}

// RouteList walks the real router and returns every route, sorted by path
// and then method. It is the source of server/api/rust/parity/routes.json
// (see cmd/requara-routes), so the list can't drift from the code.
func RouteList() ([]Route, error) {
	// Routes only reads the config for the static UI; no other dependency is used.
	s := &Server{cfg: &config.Config{}}
	var out []Route
	err := chi.Walk(s.router(), func(method, route string, handler http.Handler, _ ...func(http.Handler) http.Handler) error {
		out = append(out, Route{Method: method, Path: route, Handler: handlerName(handler)})
		return nil
	})
	if err != nil {
		return nil, err
	}
	sort.Slice(out, func(i, j int) bool {
		if out[i].Path != out[j].Path {
			return out[i].Path < out[j].Path
		}
		return out[i].Method < out[j].Method
	})
	return out, nil
}

// handlerName is the Go function behind a handler, such as
// "github.com/anilcharles/requara/server/api/internal/api.(*Server).me-fm".
func handlerName(h http.Handler) string {
	v := reflect.ValueOf(h)
	if v.Kind() != reflect.Func {
		return v.Type().String()
	}
	if f := runtime.FuncForPC(v.Pointer()); f != nil {
		return f.Name()
	}
	return "unknown"
}
