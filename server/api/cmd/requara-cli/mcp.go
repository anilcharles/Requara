package main

// requara-cli mcp: a Model Context Protocol server over stdio that wraps the
// Requara HTTP API, so Claude Code and other MCP clients can read and change
// collections, folders, requests and environments, send requests, run
// collections and read History.
//
//	claude mcp add requara -- requara-cli mcp --server https://requara.example.com --key rk_…
//
// Every call carries X-Requara-Client: mcp. The server refuses those calls
// unless the key's user has turned on MCP access in Settings, and records
// each change in the audit log as that user, marked MCP. What a key may do
// is set by its scopes. Secret variable values never leave the server: the
// API returns secrets by name only.

import (
	"bufio"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/url"
	"strings"
)

const mcpProtocolVersion = "2025-06-18"

type rpcMessage struct {
	JSONRPC string          `json:"jsonrpc"`
	ID      json.RawMessage `json:"id,omitempty"`
	Method  string          `json:"method,omitempty"`
	Params  json.RawMessage `json:"params,omitempty"`
}

type rpcError struct {
	Code    int    `json:"code"`
	Message string `json:"message"`
}

type mcpTool struct {
	Name        string         `json:"name"`
	Description string         `json:"description"`
	InputSchema map[string]any `json:"inputSchema"`
	Annotations map[string]any `json:"annotations,omitempty"`
	call        func(c *client, args map[string]any) (any, error)
}

// schema builds a JSON Schema object; each prop is "name:type:description",
// a leading "*" marks it required.
func schema(props ...string) map[string]any {
	p := map[string]any{}
	req := []string{}
	for _, s := range props {
		parts := strings.SplitN(s, ":", 3)
		name := parts[0]
		if strings.HasPrefix(name, "*") {
			name = name[1:]
			req = append(req, name)
		}
		p[name] = map[string]any{"type": parts[1], "description": parts[2]}
	}
	return map[string]any{"type": "object", "properties": p, "required": req}
}

func str(args map[string]any, k string) string { s, _ := args[k].(string); return s }

func need(args map[string]any, keys ...string) error {
	for _, k := range keys {
		if str(args, k) == "" {
			return fmt.Errorf("%s is required", k)
		}
	}
	return nil
}

func esc(s string) string { return url.PathEscape(s) }

// variableText is the text a variable is saved as: a string as it is, anything
// else as the JSON it was given as, so 1000000 stays 1000000.
func variableText(v any) (string, error) {
	switch v := v.(type) {
	case nil:
		return "", errors.New("null is not a value: give text, or name the variable in remove")
	case string:
		return v, nil
	}
	var b strings.Builder
	enc := json.NewEncoder(&b)
	enc.SetEscapeHTML(false)
	err := enc.Encode(v)
	return strings.TrimSuffix(b.String(), "\n"), err
}

type treeRequest struct {
	ID     string `json:"id"`
	Name   string `json:"name"`
	Method string `json:"method"`
}

type treeCollection struct {
	ID      string `json:"id"`
	Kind    string `json:"kind"`
	Name    string `json:"name"`
	Folders []struct {
		Name     string        `json:"name"`
		Requests []treeRequest `json:"requests"`
	} `json:"folders"`
}

func (c *client) tree() ([]treeCollection, error) {
	var cols []treeCollection
	err := c.do("GET", "/api/collections", nil, &cols)
	return cols, err
}

func (c *client) findCollection(id string) (*treeCollection, error) {
	cols, err := c.tree()
	if err != nil {
		return nil, err
	}
	for i := range cols {
		if cols[i].ID == id || strings.EqualFold(cols[i].Name, id) {
			return &cols[i], nil
		}
	}
	return nil, fmt.Errorf("no collection %q", id)
}

// folderRequests lists the ids of the requests in a collection's folder.
func (c *client) folderRequests(collection, folder string) ([]string, error) {
	col, err := c.findCollection(collection)
	if err != nil {
		return nil, err
	}
	var ids []string
	for _, f := range col.Folders {
		if f.Name == folder {
			for _, r := range f.Requests {
				ids = append(ids, r.ID)
			}
		}
	}
	if ids == nil {
		return nil, fmt.Errorf("no folder %q in %s", folder, col.Name)
	}
	return ids, nil
}

func (c *client) patchRequest(id string, changes map[string]any) (map[string]any, error) {
	var cur map[string]any
	if err := c.do("GET", "/api/requests/"+esc(id), nil, &cur); err != nil {
		return nil, err
	}
	for k, v := range changes {
		cur[k] = v
	}
	var out map[string]any
	err := c.do("PUT", "/api/requests/"+esc(id), cur, &out)
	return out, err
}

type variable struct {
	Key      string `json:"key"`
	Value    string `json:"value"`
	Kind     string `json:"kind"`
	Enabled  bool   `json:"enabled"`
	HasValue bool   `json:"hasValue"`
	Keep     bool   `json:"keep,omitempty"`
}

var ok = map[string]any{"ok": true}

func mcpTools() []mcpTool {
	readOnly := map[string]any{"readOnlyHint": true}
	destructive := map[string]any{"destructiveHint": true}
	tools := []mcpTool{
		{Name: "list_collections", Description: "List collections (and APIs and Scratch) with their folders and requests.", InputSchema: schema(), Annotations: readOnly,
			call: func(c *client, a map[string]any) (any, error) { return c.tree() }},
		{Name: "create_collection", Description: "Create a collection.", InputSchema: schema("*name:string:collection name"),
			call: func(c *client, a map[string]any) (any, error) {
				if err := need(a, "name"); err != nil {
					return nil, err
				}
				var out any
				return out, c.do("POST", "/api/collections", map[string]any{"name": str(a, "name")}, &out)
			}},
		{Name: "rename_collection", Description: "Rename a collection.", InputSchema: schema("*id:string:collection id", "*name:string:new name"),
			call: func(c *client, a map[string]any) (any, error) {
				if err := need(a, "id", "name"); err != nil {
					return nil, err
				}
				return ok, c.do("PATCH", "/api/collections/"+esc(str(a, "id")), map[string]any{"name": str(a, "name")}, nil)
			}},
		{Name: "delete_collection", Description: "Delete a collection and its requests.", InputSchema: schema("*id:string:collection id"), Annotations: destructive,
			call: func(c *client, a map[string]any) (any, error) {
				if err := need(a, "id"); err != nil {
					return nil, err
				}
				return ok, c.do("DELETE", "/api/collections/"+esc(str(a, "id")), nil, nil)
			}},
		{Name: "list_folders", Description: "List a collection's folders and how many requests each holds. A folder exists while it holds a request: create one with create_request and a folder name.", InputSchema: schema("*collection:string:collection id or name"), Annotations: readOnly,
			call: func(c *client, a map[string]any) (any, error) {
				if err := need(a, "collection"); err != nil {
					return nil, err
				}
				col, err := c.findCollection(str(a, "collection"))
				if err != nil {
					return nil, err
				}
				out := []map[string]any{}
				for _, f := range col.Folders {
					out = append(out, map[string]any{"name": f.Name, "requests": len(f.Requests)})
				}
				return out, nil
			}},
		{Name: "rename_folder", Description: "Rename a folder (moves its requests to the new folder name).", InputSchema: schema("*collection:string:collection id or name", "*folder:string:folder name", "*name:string:new folder name"),
			call: func(c *client, a map[string]any) (any, error) {
				if err := need(a, "collection", "folder", "name"); err != nil {
					return nil, err
				}
				ids, err := c.folderRequests(str(a, "collection"), str(a, "folder"))
				if err != nil {
					return nil, err
				}
				for _, id := range ids {
					if _, err := c.patchRequest(id, map[string]any{"folder": str(a, "name")}); err != nil {
						return nil, err
					}
				}
				return map[string]any{"moved": len(ids)}, nil
			}},
		{Name: "delete_folder", Description: "Delete a folder and every request in it.", InputSchema: schema("*collection:string:collection id or name", "*folder:string:folder name"), Annotations: destructive,
			call: func(c *client, a map[string]any) (any, error) {
				if err := need(a, "collection", "folder"); err != nil {
					return nil, err
				}
				ids, err := c.folderRequests(str(a, "collection"), str(a, "folder"))
				if err != nil {
					return nil, err
				}
				for _, id := range ids {
					if err := c.do("DELETE", "/api/requests/"+esc(id), nil, nil); err != nil {
						return nil, err
					}
				}
				return map[string]any{"deleted": len(ids)}, nil
			}},
		{Name: "get_request", Description: "Read a saved request: method, URL, params, headers, body, auth, scripts.", InputSchema: schema("*id:string:request id"), Annotations: readOnly,
			call: func(c *client, a map[string]any) (any, error) {
				if err := need(a, "id"); err != nil {
					return nil, err
				}
				var out any
				return out, c.do("GET", "/api/requests/"+esc(str(a, "id")), nil, &out)
			}},
		{Name: "create_request", Description: "Create a request. Without collectionId it goes to Scratch.",
			InputSchema: schema("*name:string:request name", "method:string:HTTP method (default GET)", "url:string:URL; {{variables}} allowed",
				"collectionId:string:collection id", "folder:string:folder name", "headers:array:[{key, value, enabled}]", "params:array:[{key, value, enabled}]",
				"bodyMode:string:none, raw, json, form, urlencoded…", "body:string:request body", "preScript:string:pre-request script", "postScript:string:test script"),
			call: func(c *client, a map[string]any) (any, error) {
				if err := need(a, "name"); err != nil {
					return nil, err
				}
				var out any
				return out, c.do("POST", "/api/requests", a, &out)
			}},
		{Name: "update_request", Description: "Change a request: only the fields given in changes are replaced (name, method, url, folder, headers, params, bodyMode, body, auth, preScript, postScript, settings).",
			InputSchema: schema("*id:string:request id", "*changes:object:fields to change"),
			call: func(c *client, a map[string]any) (any, error) {
				changes, _ := a["changes"].(map[string]any)
				if err := need(a, "id"); err != nil || changes == nil {
					return nil, errors.New("id and changes are required")
				}
				return c.patchRequest(str(a, "id"), changes)
			}},
		{Name: "delete_request", Description: "Delete a request.", InputSchema: schema("*id:string:request id"), Annotations: destructive,
			call: func(c *client, a map[string]any) (any, error) {
				if err := need(a, "id"); err != nil {
					return nil, err
				}
				return ok, c.do("DELETE", "/api/requests/"+esc(str(a, "id")), nil, nil)
			}},
		{Name: "send_request", Description: "Send a saved request and return its response. The value of every secret stored in the workspace is shown as •••••••• wherever it appears, in the request and in the response (headers, body, logs); a secret shorter than 4 characters is not masked.", InputSchema: schema("*id:string:request id", "environmentId:string:environment id (default: your active one)"),
			call: func(c *client, a map[string]any) (any, error) {
				if err := need(a, "id"); err != nil {
					return nil, err
				}
				var out any
				return out, c.do("POST", "/api/requests/"+esc(str(a, "id"))+"/send", map[string]any{"environmentId": str(a, "environmentId")}, &out)
			}},
		{Name: "run_collection", Description: "Run every request in a collection and return the test results.", InputSchema: schema("*id:string:collection id", "environmentId:string:environment id", "iterations:integer:how many times (default 1)"),
			call: func(c *client, a map[string]any) (any, error) {
				if err := need(a, "id"); err != nil {
					return nil, err
				}
				body := map[string]any{"environmentId": str(a, "environmentId")}
				if n, ok := a["iterations"].(json.Number); ok {
					f, _ := n.Float64()
					body["iterations"] = int(f)
				}
				var out any
				return out, c.do("POST", "/api/collections/"+esc(str(a, "id"))+"/run", body, &out)
			}},
		{Name: "list_environments", Description: "List environments.", InputSchema: schema(), Annotations: readOnly,
			call: func(c *client, a map[string]any) (any, error) {
				var out any
				return out, c.do("GET", "/api/environments", nil, &out)
			}},
		{Name: "get_environment", Description: "Read an environment's variables. Secrets show by name only, never their value.", InputSchema: schema("*id:string:environment id"), Annotations: readOnly,
			call: func(c *client, a map[string]any) (any, error) {
				if err := need(a, "id"); err != nil {
					return nil, err
				}
				var vars []variable
				if err := c.do("GET", "/api/environments/"+esc(str(a, "id"))+"/variables", nil, &vars); err != nil {
					return nil, err
				}
				for i := range vars {
					if vars[i].Kind == "secret" {
						vars[i].Value = "" // never returned by the server either
					}
				}
				return vars, nil
			}},
		{Name: "create_environment", Description: "Create an environment.", InputSchema: schema("*name:string:environment name", "color:string:#RRGGBB"),
			call: func(c *client, a map[string]any) (any, error) {
				if err := need(a, "name"); err != nil {
					return nil, err
				}
				var out any
				return out, c.do("POST", "/api/environments", map[string]any{"name": str(a, "name"), "color": str(a, "color")}, &out)
			}},
		{Name: "update_environment", Description: "Rename an environment or change its colour.", InputSchema: schema("*id:string:environment id", "name:string:new name", "color:string:#RRGGBB"),
			call: func(c *client, a map[string]any) (any, error) {
				if err := need(a, "id"); err != nil {
					return nil, err
				}
				body := map[string]any{}
				for _, k := range []string{"name", "color"} {
					if v := str(a, k); v != "" {
						body[k] = v
					}
				}
				return ok, c.do("PATCH", "/api/environments/"+esc(str(a, "id")), body, nil)
			}},
		{Name: "delete_environment", Description: "Delete an environment and its variables.", InputSchema: schema("*id:string:environment id"), Annotations: destructive,
			call: func(c *client, a map[string]any) (any, error) {
				if err := need(a, "id"); err != nil {
					return nil, err
				}
				return ok, c.do("DELETE", "/api/environments/"+esc(str(a, "id")), nil, nil)
			}},
		{Name: "set_environment_variables", Description: "Set or remove variables in an environment; other variables, and stored secrets, stay as they are.",
			InputSchema: schema("*id:string:environment id", "set:object:{key: value} to add or change (plain variables)", "secrets:object:{key: value} to add or change as secrets", "remove:array:keys to remove"),
			call: func(c *client, a map[string]any) (any, error) {
				if err := need(a, "id"); err != nil {
					return nil, err
				}
				// One server-side PATCH: the server merges under a lock, so a
				// concurrent edit to other variables is never overwritten.
				body := map[string]any{}
				for _, k := range []string{"set", "secrets"} {
					texts := map[string]string{}
					values, _ := a[k].(map[string]any)
					for name, v := range values {
						s, err := variableText(v)
						if err != nil {
							return nil, fmt.Errorf("%s.%s: %w", k, name, err)
						}
						texts[name] = s
					}
					body[k] = texts
				}
				remove := []string{}
				removed, _ := a["remove"].([]any)
				for _, v := range removed {
					s, err := variableText(v)
					if err != nil {
						return nil, fmt.Errorf("remove: %w", err)
					}
					remove = append(remove, s)
				}
				body["remove"] = remove
				var saved []variable
				if err := c.do("PATCH", "/api/environments/"+esc(str(a, "id"))+"/variables", body, &saved); err != nil {
					return nil, err
				}
				names := []string{}
				for _, v := range saved {
					names = append(names, v.Key)
				}
				return map[string]any{"variables": names}, nil
			}},
		{Name: "list_history", Description: "Read History: the latest sent requests (up to 200).", InputSchema: schema("q:string:filter by URL text or status", "method:string:HTTP method"), Annotations: readOnly,
			call: func(c *client, a map[string]any) (any, error) {
				q := url.Values{}
				for _, k := range []string{"q", "method"} {
					if v := str(a, k); v != "" {
						q.Set(k, v)
					}
				}
				var out any
				return out, c.do("GET", "/api/history?"+q.Encode(), nil, &out)
			}},
		{Name: "get_history", Description: "Read one History entry: the request sent and the response, with secret values shown as ••••••••.", InputSchema: schema("*id:string:history id"), Annotations: readOnly,
			call: func(c *client, a map[string]any) (any, error) {
				if err := need(a, "id"); err != nil {
					return nil, err
				}
				var out any
				return out, c.do("GET", "/api/history/"+esc(str(a, "id")), nil, &out)
			}},
	}
	return tools
}

// serveMCP answers MCP JSON-RPC messages, one per line, until in ends.
func serveMCP(c *client, in io.Reader, out io.Writer, version string) error {
	tools := mcpTools()
	byName := map[string]mcpTool{}
	for _, t := range tools {
		byName[t.Name] = t
	}
	enc := json.NewEncoder(out)
	reply := func(id json.RawMessage, result any, rerr *rpcError) error {
		msg := map[string]any{"jsonrpc": "2.0", "id": id}
		if rerr != nil {
			msg["error"] = rerr
		} else {
			msg["result"] = result
		}
		return enc.Encode(msg)
	}
	sc := bufio.NewScanner(in)
	sc.Buffer(make([]byte, 1<<20), 64<<20)
	for sc.Scan() {
		line := strings.TrimSpace(sc.Text())
		if line == "" {
			continue
		}
		var m rpcMessage
		if err := json.Unmarshal([]byte(line), &m); err != nil {
			if err := reply(json.RawMessage("null"), nil, &rpcError{-32700, "parse error"}); err != nil {
				return err
			}
			continue
		}
		if len(m.ID) == 0 { // a notification: nothing to answer
			continue
		}
		var err error
		switch m.Method {
		case "initialize":
			var p struct {
				ProtocolVersion string `json:"protocolVersion"`
			}
			_ = json.Unmarshal(m.Params, &p)
			v := mcpProtocolVersion
			if p.ProtocolVersion != "" {
				v = p.ProtocolVersion
			}
			err = reply(m.ID, map[string]any{
				"protocolVersion": v,
				"capabilities":    map[string]any{"tools": map[string]any{}},
				"serverInfo":      map[string]any{"name": "requara", "version": version},
				"instructions":    "Requara API client data: collections, folders, requests, environments and History. Secret variable values are never returned.",
			}, nil)
		case "ping":
			err = reply(m.ID, map[string]any{}, nil)
		case "tools/list":
			err = reply(m.ID, map[string]any{"tools": tools}, nil)
		case "tools/call":
			var p struct {
				Name      string         `json:"name"`
				Arguments map[string]any `json:"arguments"`
			}
			_ = unmarshal(m.Params, &p)
			t, found := byName[p.Name]
			if !found {
				err = reply(m.ID, nil, &rpcError{-32602, "unknown tool " + p.Name})
				break
			}
			if p.Arguments == nil {
				p.Arguments = map[string]any{}
			}
			res, cerr := t.call(c, p.Arguments)
			if cerr != nil {
				err = reply(m.ID, map[string]any{"isError": true, "content": []map[string]any{{"type": "text", "text": cerr.Error()}}}, nil)
				break
			}
			text, _ := json.MarshalIndent(res, "", "  ")
			err = reply(m.ID, map[string]any{"content": []map[string]any{{"type": "text", "text": string(text)}}}, nil)
		default:
			err = reply(m.ID, nil, &rpcError{-32601, "method not found: " + m.Method})
		}
		if err != nil {
			return err
		}
	}
	return sc.Err()
}
