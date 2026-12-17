package api

import (
	"encoding/json"
	"net/http"
	"strings"
	"testing"
)

// Issue #980: a workspace secret pasted literally into stored data (a request
// header, a collection variable, a plain environment variable) is masked in
// every answer to an MCP caller, as History masks it; other clients and the
// stored rows are unchanged.
func TestMCPMasksSecretsInEveryAnswer(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	const secret, secret2 = "tok-980-aaaaaaaa", "tok-980-bbbbbbbb"
	var env struct{ ID string }
	decode(t, e.call(owner, "POST", "/api/environments", map[string]any{"name": "Staging"}), http.StatusCreated, &env)
	want(t, e.call(owner, "PUT", "/api/environments/"+env.ID+"/variables", []map[string]any{
		{"key": "tok", "value": secret, "kind": "secret", "enabled": true},
		{"key": "pasted", "value": "Bearer " + secret, "kind": "default", "enabled": true},
		{"key": "port", "value": "1234", "kind": "secret", "enabled": true}, // digits: ids, numbers and the JSON stay
		{"key": "other", "value": secret2, "kind": "secret", "enabled": true},
	}), http.StatusOK)
	var col struct{ ID string }
	decode(t, e.call(owner, "POST", "/api/collections", map[string]any{"name": "C"}), http.StatusCreated, &col)
	want(t, e.call(owner, "PUT", "/api/collections/"+col.ID+"/settings", map[string]any{
		"variables": []map[string]any{{"key": "k", "value": secret, "enabled": true}},
		"auth":      map[string]any{"type": "bearer", "token": secret},
	}), http.StatusOK)
	var d requestDoc
	decode(t, e.call(owner, "POST", "/api/requests", map[string]any{
		"name": "r " + secret, "method": "GET", "url": "https://api.example.test/x?k=" + secret, "collectionId": col.ID,
		"headers":  []map[string]any{{"key": "X-Key", "value": secret, "enabled": true}},
		"settings": map[string]any{"timeoutMs": 1234},
	}), http.StatusCreated, &d)

	token := "rk_test_mcp_980"
	e.exec(`INSERT INTO api_keys (user_id, name, prefix, last4, hash, scopes) VALUES ('olivia', 'mcp', 'rk_test', 'xxxx', $1, '{"full access"}')`, hashToken(token))
	e.exec(`UPDATE users SET prefs = prefs || '{"mcpAccess": true}' WHERE id = 'olivia'`)
	mcp := "X-Requara-Client: mcp"

	for _, path := range []string{
		"/api/requests/" + d.ID, "/api/collections", "/api/collections/" + col.ID + "/settings",
		"/api/environments", "/api/environments/" + env.ID + "/variables",
	} {
		rec := e.call(token, "GET", path, nil, mcp)
		want(t, rec, http.StatusOK)
		masked := strings.Contains(rec.Body.String(), mcpMask) || path == "/api/environments" // names only
		if strings.Contains(rec.Body.String(), secret) || !masked {
			t.Errorf("MCP %s: %s", path, rec.Body.String())
		}
		if !json.Valid(rec.Body.Bytes()) {
			t.Errorf("MCP %s is not JSON: %s", path, rec.Body.String())
		}
		if path == "/api/requests/"+d.ID && (!strings.Contains(rec.Body.String(), `"timeoutMs":1234`) || !strings.Contains(rec.Body.String(), `"id":"`+d.ID+`"`)) {
			t.Errorf("a digit-only secret changed a number or an id: %s", rec.Body.String())
		}
		// Others get what is stored.
		if path != "/api/environments" && !strings.Contains(e.call(token, "GET", path, nil).Body.String(), secret) {
			t.Errorf("%s without MCP lost the value", path)
		}
	}
	// The answer to a change is masked too.
	rec := e.call(token, "POST", "/api/requests", map[string]any{"name": "new " + secret, "collectionId": col.ID}, mcp)
	want(t, rec, http.StatusCreated)
	if strings.Contains(rec.Body.String(), secret) {
		t.Errorf("create answer: %s", rec.Body.String())
	}

	// update_request reads the masked request, changes the name and writes it
	// all back: the masked fields keep their stored values.
	var read map[string]any
	decode(t, e.call(token, "GET", "/api/requests/"+d.ID, nil, mcp), http.StatusOK, &read)
	read["name"] = "renamed"
	want(t, e.call(token, "PUT", "/api/requests/"+d.ID, read, mcp), http.StatusOK)
	var url, headers, name string
	e.scan(&url, `SELECT url FROM requests WHERE id=$1`, d.ID)
	e.scan(&headers, `SELECT headers::text FROM requests WHERE id=$1`, d.ID)
	e.scan(&name, `SELECT name FROM requests WHERE id=$1`, d.ID)
	if !strings.Contains(url, secret) || !strings.Contains(headers, secret) || name != "renamed" {
		t.Errorf("after the write-back: url %q headers %q name %q", url, headers, name)
	}
	// A changed field with the mask in it is refused, and nothing is stored.
	read["url"] = "https://other.example.test/?k=" + mcpMask
	rec = e.call(token, "PUT", "/api/requests/"+d.ID, read, mcp)
	want(t, rec, http.StatusBadRequest)
	if !strings.Contains(errorOf(rec), "url holds "+mcpMask) {
		t.Errorf("error = %q", errorOf(rec))
	}
	e.scan(&url, `SELECT url FROM requests WHERE id=$1`, d.ID)
	if !strings.Contains(url, secret) {
		t.Errorf("url = %q", url)
	}
	// A new value with the mask in it, where nothing was read, is refused too.
	rec = e.call(token, "PATCH", "/api/environments/"+env.ID+"/variables", map[string]any{"set": map[string]string{"a": mcpMask}}, mcp)
	want(t, rec, http.StatusBadRequest)
	// The same with the mask written as JSON escapes, as clients that escape
	// everything but ASCII send it (issue #1031).
	escaped := strings.Repeat(`\u2022`, 8)
	rec = e.call(token, "PATCH", "/api/environments/"+env.ID+"/variables", `{"set": {"a": "`+escaped+`"}}`, mcp)
	want(t, rec, http.StatusBadRequest)
	// And with something after the value, which the handler would ignore.
	for _, after := range []string{" {}", " x", "\n[1]"} {
		rec = e.call(token, "PATCH", "/api/environments/"+env.ID+"/variables", `{"set": {"b": "`+mcpMask+`"}}`+after, mcp)
		want(t, rec, http.StatusBadRequest)
	}
	if n := e.count(`SELECT count(*) FROM env_vars WHERE env_id::text=$1 AND key IN ('a', 'b')`, env.ID); n != 0 {
		t.Errorf("%d masked variables stored", n)
	}
	read["url"] = "https://other.example.test/?k=" + mcpMask
	b, _ := json.Marshal(read)
	rec = e.call(token, "PUT", "/api/requests/"+d.ID, strings.ReplaceAll(string(b), mcpMask, escaped), mcp)
	want(t, rec, http.StatusBadRequest)
	e.scan(&url, `SELECT url FROM requests WHERE id=$1`, d.ID)
	if !strings.Contains(url, secret) {
		t.Errorf("an escaped mask was stored: url = %q", url)
	}
	// Items of a list are matched to the ones they were read from: deleting or
	// moving a header leaves each secret with its own header.
	header := func(k, v string) map[string]any { return map[string]any{"key": k, "value": v, "enabled": true} }
	want(t, e.call(owner, "PUT", "/api/requests/"+d.ID, map[string]any{"name": "two", "method": "GET", "url": "https://api.example.test/",
		"headers": []any{header("X-A", secret), header("X-B", secret2), header("X-C", "plain")}}), http.StatusOK)
	headersNow := func() (h []map[string]any) {
		var raw string
		e.scan(&raw, `SELECT headers::text FROM requests WHERE id=$1`, d.ID)
		_ = json.Unmarshal([]byte(raw), &h)
		return h
	}
	decode(t, e.call(token, "GET", "/api/requests/"+d.ID, nil, mcp), http.StatusOK, &read)
	hs := read["headers"].([]any)
	read["headers"] = []any{hs[2], hs[1], hs[0]} // reversed
	want(t, e.call(token, "PUT", "/api/requests/"+d.ID, read, mcp), http.StatusOK)
	if h := headersNow(); len(h) != 3 || h[0]["value"] != "plain" || h[1]["value"] != secret2 || h[2]["value"] != secret {
		t.Errorf("after reversing: %v", h)
	}
	decode(t, e.call(token, "GET", "/api/requests/"+d.ID, nil, mcp), http.StatusOK, &read)
	hs = read["headers"].([]any)
	read["headers"] = []any{hs[1]} // X-C and X-A deleted, X-B kept
	want(t, e.call(token, "PUT", "/api/requests/"+d.ID, read, mcp), http.StatusOK)
	if h := headersNow(); len(h) != 1 || h[0]["key"] != "X-B" || h[0]["value"] != secret2 {
		t.Errorf("after deleting: %v", h)
	}
	// A masked item that isn't one of the stored ones, or could be two, is refused.
	decode(t, e.call(token, "GET", "/api/requests/"+d.ID, nil, mcp), http.StatusOK, &read)
	read["headers"] = []any{header("X-New", mcpMask)}
	want(t, e.call(token, "PUT", "/api/requests/"+d.ID, read, mcp), http.StatusBadRequest)
	want(t, e.call(owner, "PUT", "/api/requests/"+d.ID, map[string]any{"name": "two", "method": "GET", "url": "https://api.example.test/",
		"headers": []any{header("X", secret), header("X", secret2)}}), http.StatusOK)
	decode(t, e.call(token, "GET", "/api/requests/"+d.ID, nil, mcp), http.StatusOK, &read)
	read["headers"] = []any{read["headers"].([]any)[0]}
	want(t, e.call(token, "PUT", "/api/requests/"+d.ID, read, mcp), http.StatusBadRequest)

	// The collection settings written back as read keep their secret.
	var settings map[string]any
	decode(t, e.call(token, "GET", "/api/collections/"+col.ID+"/settings", nil, mcp), http.StatusOK, &settings)
	want(t, e.call(token, "PUT", "/api/collections/"+col.ID+"/settings", settings, mcp), http.StatusOK)
	if rec := e.call(owner, "GET", "/api/collections/"+col.ID+"/settings", nil); strings.Count(rec.Body.String(), secret) != 2 {
		t.Errorf("settings after the write-back: %s", rec.Body.String())
	}
	// Errors are masked: a refused value is quoted back in some of them.
	rec = e.call(token, "PUT", "/api/requests/"+d.ID, `{"name": 1}`+"x"+secret, mcp)
	if strings.Contains(rec.Body.String(), secret) {
		t.Errorf("error answer: %s", rec.Body.String())
	}
}

func TestMaskJSONLeavesNumbersIdsAndKeys(t *testing.T) {
	in := `{"id":"ab1234","createdAt":"2026-1234","n":1234,"1234":"x 1234 y","list":["1234",{"workspaceId":"1234"}],"big":12345678901234567890}`
	out, err := maskJSON([]byte(in), []string{"1234", "abc"})
	if err != nil {
		t.Fatal(err)
	}
	want := `{"1234":"x •••••••• y","big":12345678901234567890,"createdAt":"2026-1234","id":"ab1234","list":["••••••••",{"workspaceId":"1234"}],"n":1234}` + "\n"
	if string(out) != want {
		t.Errorf("got  %s\nwant %s", out, want)
	}
}
