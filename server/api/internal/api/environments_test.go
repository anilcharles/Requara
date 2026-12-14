package api

import (
	"net/http"
	"strings"
	"testing"

	"github.com/anilcharles/requara/server/api/internal/testbao"
)

type envList struct {
	Items []struct {
		ID, Name, Color string
		IsGlobal        bool
		Count           int
	}
	ActiveID string
}

func newEnvironment(t *testing.T, e *testEnv, token string, body map[string]any) string {
	t.Helper()
	var out struct{ ID string }
	decode(t, e.call(token, "POST", "/api/environments", body), http.StatusCreated, &out)
	return out.ID
}

func TestEnvironmentCreateAndList(t *testing.T) {
	e, ws, owner := oneWorkspace(t)

	var list envList
	decode(t, e.call(owner, "GET", "/api/environments", nil), http.StatusOK, &list)
	if list.Items == nil || len(list.Items) != 0 || list.ActiveID != "" {
		t.Errorf("a new workspace: %+v", list)
	}

	staging := newEnvironment(t, e, owner, map[string]any{"name": "  Staging ", "color": "#FAAD14"})
	prod := newEnvironment(t, e, owner, map[string]any{"name": "Production"})
	e.exec(`INSERT INTO environments (workspace_id, name, is_global, sort) VALUES ($1, 'Globals', true, 0)`, ws)
	want(t, e.call(owner, "PUT", "/api/environments/"+prod+"/variables", []map[string]any{
		{"key": "a", "value": "1", "enabled": true}, {"key": "b", "value": "2", "enabled": true},
	}), http.StatusOK)

	decode(t, e.call(owner, "GET", "/api/environments", nil), http.StatusOK, &list)
	if len(list.Items) != 3 {
		t.Fatalf("%d environments, want 3: %+v", len(list.Items), list)
	}
	// Same sort: by name; the globals environment last.
	if a, b, c := list.Items[0], list.Items[1], list.Items[2]; a.ID != prod || a.Count != 2 || a.Color != "#1677FF" ||
		b.ID != staging || b.Name != "Staging" || b.Color != "#FAAD14" || b.Count != 0 || !c.IsGlobal {
		t.Errorf("list: %+v", list.Items)
	}
	if list.ActiveID != prod {
		t.Errorf("activeId = %q, want the first environment that is not the globals", list.ActiveID)
	}

	// The saved choice wins when it still exists; a globals id never does.
	for pref, wantActive := range map[string]string{staging: staging, list.Items[2].ID: prod, "gone": prod} {
		e.exec(`UPDATE users SET prefs = jsonb_build_object('activeEnvironmentId', $1::text) WHERE id = 'olivia'`, pref)
		decode(t, e.call(owner, "GET", "/api/environments", nil), http.StatusOK, &list)
		if list.ActiveID != wantActive {
			t.Errorf("preference %q: activeId = %q, want %q", pref, list.ActiveID, wantActive)
		}
	}
}

func TestEnvironmentRefusals(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	id := newEnvironment(t, e, owner, map[string]any{"name": "Staging"})
	const missing = "/api/environments/00000000-0000-0000-0000-000000000000/variables"

	want(t, e.call(owner, "POST", "/api/environments", map[string]any{"name": " "}), http.StatusBadRequest)
	want(t, e.call(owner, "POST", "/api/environments", map[string]any{"name": "Staging"}), http.StatusConflict)
	want(t, e.call(owner, "POST", "/api/environments", "{"), http.StatusBadRequest)
	want(t, e.call(owner, "GET", missing, nil), http.StatusNotFound)
	want(t, e.call(owner, "PUT", missing, []any{}), http.StatusNotFound)
	want(t, e.call(owner, "PUT", "/api/environments/"+id+"/variables", map[string]any{"key": "not a list"}), http.StatusBadRequest)
	if n := e.count(`SELECT count(*) FROM environments`); n != 1 {
		t.Errorf("%d environments, want 1", n)
	}
}

func TestVariablesSavedAreWhatIsLoaded(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	id := newEnvironment(t, e, owner, map[string]any{"name": "Staging"})
	path := "/api/environments/" + id + "/variables"

	var saved, loaded []varOut
	decode(t, e.call(owner, "PUT", path, []map[string]any{
		{"key": " base_url ", "value": "https://staging.test/ü", "enabled": true},
		{"key": "", "value": "a row without a key is dropped", "enabled": true},
		{"key": "disabled", "value": "x", "enabled": false},
		{"key": "from_script", "value": "s", "kind": "script", "enabled": true},
		{"key": "empty", "value": "", "kind": "made-up", "enabled": true},
	}), http.StatusOK, &saved)
	decode(t, e.call(owner, "GET", path, nil), http.StatusOK, &loaded)
	for name, got := range map[string][]varOut{"save response": saved, "loaded": loaded} {
		for i := range got {
			if got[i].ID == "" {
				t.Errorf("%s: row %d has no id", name, i)
			}
			got[i].ID = ""
		}
		same(t, name, got, []varOut{ // in the order sent
			{Key: "base_url", Value: "https://staging.test/ü", Kind: "default", Enabled: true, HasValue: true},
			{Key: "disabled", Value: "x", Kind: "default", Enabled: false, HasValue: true},
			{Key: "from_script", Value: "s", Kind: "script", Enabled: true, HasValue: true},
			{Key: "empty", Value: "", Kind: "default", Enabled: true, HasValue: false},
		})
	}

	// A save replaces the whole list.
	decode(t, e.call(owner, "PUT", path, []map[string]any{{"key": "only", "value": "1", "enabled": true}}), http.StatusOK, &saved)
	if len(saved) != 1 || saved[0].Key != "only" {
		t.Errorf("after replacing: %+v", saved)
	}
	decode(t, e.call(owner, "PUT", path, []any{}), http.StatusOK, &saved)
	if saved == nil || len(saved) != 0 {
		t.Errorf("after saving an empty list: %v", saved)
	}
}

func TestSecretVariablesAreWriteOnly(t *testing.T) {
	e, ws, owner := oneWorkspace(t)
	id := newEnvironment(t, e, owner, map[string]any{"name": "Staging"})
	path := "/api/environments/" + id + "/variables"
	stored := func(key string) (value, ciphertext string) {
		t.Helper()
		if err := e.db.QueryRow(t.Context(), `SELECT value, ciphertext FROM env_vars WHERE env_id::text = $1 AND key = $2`, id, key).Scan(&value, &ciphertext); err != nil {
			t.Fatal(err)
		}
		return
	}

	rec := e.call(owner, "PUT", path, []map[string]any{
		{"key": "api_key", "value": "sk-live-1234", "kind": "secret", "enabled": true},
		{"key": "unset", "value": "", "kind": "secret", "enabled": true},
	})
	var vars []varOut
	decode(t, rec, http.StatusOK, &vars)
	if strings.Contains(rec.Body.String(), "sk-live-1234") {
		t.Fatalf("the secret came back in the response: %s", rec.Body.String())
	}
	if v := vars[0]; v.Value != "" || !v.HasValue || v.Kind != "secret" {
		t.Errorf("api_key: %+v", v)
	}
	if v := vars[1]; v.Value != "" || v.HasValue {
		t.Errorf("unset: %+v", v)
	}
	value, ct := stored("api_key")
	if value != "" || ct != testbao.Seal("sk-live-1234") {
		t.Errorf("stored value %q ciphertext %q: want only what OpenBao encrypted", value, ct)
	}
	if !e.bao.HasKey(transitKey(ws)) {
		t.Error("the secret was not encrypted under the workspace's own key")
	}
	if rec := e.call(owner, "GET", path, nil); strings.Contains(rec.Body.String(), "sk-live-1234") || strings.Contains(rec.Body.String(), ct) {
		t.Errorf("the list shows the secret or its ciphertext: %s", rec.Body.String())
	}

	// keep: true leaves the stored secret; a new value replaces it; an
	// empty value without keep clears it.
	want(t, e.call(owner, "PUT", path, []map[string]any{{"key": "api_key", "kind": "secret", "keep": true, "enabled": true}}), http.StatusOK)
	if _, kept := stored("api_key"); kept != ct {
		t.Errorf("keep: ciphertext %q, want it unchanged", kept)
	}
	want(t, e.call(owner, "PUT", path, []map[string]any{{"key": "api_key", "value": "sk-live-5678", "kind": "secret", "enabled": true}}), http.StatusOK)
	if _, replaced := stored("api_key"); replaced != testbao.Seal("sk-live-5678") {
		t.Errorf("new value: ciphertext %q", replaced)
	}
	decode(t, e.call(owner, "PUT", path, []map[string]any{{"key": "api_key", "kind": "secret", "enabled": true}}), http.StatusOK, &vars)
	if _, cleared := stored("api_key"); cleared != "" || vars[0].HasValue {
		t.Errorf("cleared: ciphertext %q hasValue %v", cleared, vars[0].HasValue)
	}
}

// A stored secret that can't be read must stop the save: "keep" may never turn
// it into an empty secret.
func TestSavingVariablesStopsWhenAStoredSecretCannotBeRead(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	id := newEnvironment(t, e, owner, map[string]any{"name": "Staging"})
	path := "/api/environments/" + id + "/variables"
	want(t, e.call(owner, "PUT", path, []map[string]any{{"key": "api_key", "value": "sk-live-1234", "kind": "secret", "enabled": true}}), http.StatusOK)
	for _, q := range []string{
		`ALTER TABLE env_vars ALTER COLUMN ciphertext DROP NOT NULL`,
		`UPDATE env_vars SET ciphertext = NULL WHERE key = 'api_key'`,
	} {
		if _, err := e.db.Exec(t.Context(), q); err != nil {
			t.Fatal(err)
		}
	}
	want(t, e.call(owner, "PUT", path, []map[string]any{{"key": "api_key", "kind": "secret", "keep": true, "enabled": true}}), http.StatusInternalServerError)
	var n int
	if err := e.db.QueryRow(t.Context(), `SELECT count(*) FROM env_vars WHERE env_id::text = $1 AND key = 'api_key'`, id).Scan(&n); err != nil || n != 1 {
		t.Errorf("the variable must still be there: count %d, err %v", n, err)
	}
	var isNull bool
	if err := e.db.QueryRow(t.Context(), `SELECT ciphertext IS NULL FROM env_vars WHERE env_id::text = $1 AND key = 'api_key'`, id).Scan(&isNull); err != nil || !isNull {
		t.Errorf("the stored row must be untouched: null %v, err %v", isNull, err)
	}
}

func TestSavingVariablesIsAllOrNothing(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	id := newEnvironment(t, e, owner, map[string]any{"name": "Staging"})
	path := "/api/environments/" + id + "/variables"
	want(t, e.call(owner, "PUT", path, []map[string]any{{"key": "kept", "value": "1", "enabled": true}}), http.StatusOK)
	check := func(why string) {
		t.Helper()
		var vars []varOut
		decode(t, e.call(owner, "GET", path, nil), http.StatusOK, &vars)
		if len(vars) != 1 || vars[0].Key != "kept" || vars[0].Value != "1" {
			t.Errorf("%s: the variables are now %+v, want the earlier ones untouched", why, vars)
		}
	}

	rec := e.call(owner, "PUT", path, []map[string]any{
		{"key": "new", "value": "1", "enabled": true}, {"key": "twice", "value": "a", "enabled": true}, {"key": "twice", "value": "b", "enabled": true},
	})
	want(t, rec, http.StatusBadRequest)
	if errorOf(rec) != "Variable twice appears twice" {
		t.Errorf("error = %q", errorOf(rec))
	}
	check("a key sent twice")

	e.bao.Fail("transit/", http.StatusForbidden)
	want(t, e.call(owner, "PUT", path, []map[string]any{
		{"key": "new", "value": "1", "enabled": true}, {"key": "s", "value": "secret", "kind": "secret", "enabled": true},
	}), http.StatusInternalServerError)
	check("OpenBao refusing to encrypt")
}

func TestEnvironmentUpdateErrors(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	id := newEnvironment(t, e, owner, map[string]any{"name": "Staging"})
	newEnvironment(t, e, owner, map[string]any{"name": "Production"})
	want(t, e.call(owner, "PATCH", "/api/environments/"+id, map[string]any{"name": "Production"}), http.StatusConflict)
	// Any other database error is a server error, not a name clash.
	want(t, e.call(owner, "PATCH", "/api/environments/"+id, map[string]any{"name": "bad\x00name"}), http.StatusInternalServerError)
	want(t, e.call(owner, "PATCH", "/api/environments/"+id, map[string]any{"name": "QA"}), http.StatusNoContent)
}

func TestEnvironmentPatchVariables(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	id := newEnvironment(t, e, owner, map[string]any{"name": "Staging"})
	path := "/api/environments/" + id + "/variables"
	want(t, e.call(owner, "PUT", path, []map[string]any{
		{"key": "a", "value": "1", "enabled": false}, {"key": "b", "value": "2", "enabled": true}, {"key": "c", "value": "3", "enabled": true},
	}), http.StatusOK)
	// A patch changes only what it names; a variable it doesn't name stays.
	var vars []struct {
		Key, Value, Kind string
		Enabled          bool
	}
	decode(t, e.call(owner, "PATCH", path, map[string]any{"set": map[string]string{"a": "10", "d": "4"}, "remove": []string{"b"}}), http.StatusOK, &vars)
	got := []string{}
	for _, v := range vars {
		got = append(got, v.Key+"="+v.Value)
	}
	if strings.Join(got, ",") != "a=10,c=3,d=4" || vars[0].Enabled {
		t.Errorf("after patch: %+v", vars)
	}
	want(t, e.call(owner, "PATCH", path, map[string]any{"set": map[string]string{" ": "x"}}), http.StatusBadRequest)
	want(t, e.call(owner, "PATCH", "/api/environments/00000000-0000-0000-0000-000000000000/variables", map[string]any{}), http.StatusNotFound)
}

// patchVar is one variable as PATCH and GET return it.
type patchVar struct {
	Key, Value, Kind  string
	Enabled, HasValue bool
}

func patchVars(t *testing.T, e *testEnv, token, path string, body map[string]any) map[string]patchVar {
	t.Helper()
	var list []patchVar
	decode(t, e.call(token, "PATCH", path, body), http.StatusOK, &list)
	out := map[string]patchVar{}
	for _, v := range list {
		out[v.Key] = v
	}
	return out
}

func TestPatchVariablesEnabled(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	id := newEnvironment(t, e, owner, map[string]any{"name": "Staging"})
	path := "/api/environments/" + id + "/variables"
	want(t, e.call(owner, "PUT", path, []map[string]any{
		{"key": "on", "value": "1", "enabled": true}, {"key": "off", "value": "2", "enabled": false},
	}), http.StatusOK)

	// A new value keeps the enabled flag either way; a new key is enabled.
	vars := patchVars(t, e, owner, path, map[string]any{"set": map[string]string{"on": "10", "off": "20", "new": "3"}})
	if !vars["on"].Enabled || vars["off"].Enabled || !vars["new"].Enabled || vars["off"].Value != "20" {
		t.Errorf("after set: %+v", vars)
	}
	// enabled turns named keys on or off, also a key set in the same patch;
	// keys it doesn't name, or that don't exist, are left alone.
	vars = patchVars(t, e, owner, path, map[string]any{
		"set":     map[string]string{"fresh": "4"},
		"enabled": map[string]bool{"on": false, "off": true, "fresh": false, "missing": true},
	})
	if vars["on"].Enabled || !vars["off"].Enabled || vars["fresh"].Enabled || !vars["new"].Enabled {
		t.Errorf("after enabled: %+v", vars)
	}
	if _, ok := vars["missing"]; ok || len(vars) != 4 {
		t.Errorf("enabled created a variable: %+v", vars)
	}
}

func TestPatchVariablesRename(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	id := newEnvironment(t, e, owner, map[string]any{"name": "Staging"})
	path := "/api/environments/" + id + "/variables"
	want(t, e.call(owner, "PUT", path, []map[string]any{
		{"key": "a", "value": "1", "enabled": true},
		{"key": "b", "value": "2", "enabled": false},
		{"key": "tok", "value": "sk-1", "kind": "secret", "enabled": true},
		{"key": "c", "value": "3", "enabled": true},
	}), http.StatusOK)
	var ct string
	e.scan(&ct, `SELECT ciphertext FROM env_vars WHERE env_id::text=$1 AND key='tok'`, id)

	var list []patchVar
	decode(t, e.call(owner, "PATCH", path, map[string]any{"rename": map[string]string{"b": "bee", "tok": "token", "gone": "x"}}), http.StatusOK, &list)
	got := []string{}
	for _, v := range list {
		got = append(got, v.Key)
	}
	// Renamed rows keep their place, value, kind and enabled flag; a
	// missing old key is skipped.
	if strings.Join(got, ",") != "a,bee,token,c" {
		t.Errorf("order after rename: %v", got)
	}
	if v := list[1]; v.Value != "2" || v.Enabled || v.Kind != "default" {
		t.Errorf("bee: %+v", v)
	}
	if v := list[2]; v.Kind != "secret" || !v.HasValue {
		t.Errorf("token: %+v", v)
	}
	var moved string
	e.scan(&moved, `SELECT ciphertext FROM env_vars WHERE env_id::text=$1 AND key='token'`, id)
	if moved != ct {
		t.Errorf("token ciphertext %q, want %q", moved, ct)
	}

	// Renaming onto an existing key is a 409 and nothing in the patch
	// applies, not even the remove that runs before the renames.
	rec := e.call(owner, "PATCH", path, map[string]any{
		"remove": []string{"a"}, "set": map[string]string{"token": "changed"}, "rename": map[string]string{"bee": "c"},
	})
	want(t, rec, http.StatusConflict)
	vars := patchVars(t, e, owner, path, map[string]any{})
	if vars["a"].Value != "1" || vars["bee"].Value != "2" || vars["c"].Value != "3" || vars["token"].Kind != "secret" {
		t.Errorf("after the refused rename: %+v", vars)
	}
	// A key removed in the same patch is free to rename onto.
	vars = patchVars(t, e, owner, path, map[string]any{"remove": []string{"c"}, "rename": map[string]string{"bee": "c"}})
	if _, old := vars["bee"]; old || vars["c"].Value != "2" || len(vars) != 3 {
		t.Errorf("rename onto a removed key: %+v", vars)
	}
	vars = patchVars(t, e, owner, path, map[string]any{"rename": map[string]string{"c": "bee"}})
	if vars["bee"].Value != "2" {
		t.Errorf("rename back: %+v", vars)
	}
	// Rename then set under the new name, in one patch.
	vars = patchVars(t, e, owner, path, map[string]any{"rename": map[string]string{"a": "alpha"}, "set": map[string]string{"alpha": "9"}})
	if _, old := vars["a"]; old || vars["alpha"].Value != "9" {
		t.Errorf("rename and set: %+v", vars)
	}
	want(t, e.call(owner, "PATCH", path, map[string]any{"rename": map[string]string{"alpha": " "}}), http.StatusBadRequest)
}

func TestPatchVariablesRenameTogether(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	id := newEnvironment(t, e, owner, map[string]any{"name": "Staging"})
	path := "/api/environments/" + id + "/variables"
	want(t, e.call(owner, "PUT", path, []map[string]any{
		{"key": "a", "value": "1", "enabled": true},
		{"key": "b", "value": "2", "enabled": false},
		{"key": "c", "value": "3", "enabled": true},
	}), http.StatusOK)
	order := func(list []patchVar) string {
		parts := []string{}
		for _, v := range list {
			parts = append(parts, v.Key+"="+v.Value)
		}
		return strings.Join(parts, ",")
	}
	patch := func(rename map[string]string) string {
		t.Helper()
		var list []patchVar
		decode(t, e.call(owner, "PATCH", path, map[string]any{"rename": rename}), http.StatusOK, &list)
		return order(list)
	}

	// A swap: each row keeps its place, value and enabled flag.
	if got := patch(map[string]string{"a": "b", "b": "a"}); got != "b=1,a=2,c=3" {
		t.Errorf("swap: %s", got)
	}
	vars := patchVars(t, e, owner, path, map[string]any{})
	if !vars["b"].Enabled || vars["a"].Enabled {
		t.Errorf("swap moved the enabled flags: %+v", vars)
	}
	// Chains work whichever way the keys sort.
	if got := patch(map[string]string{"b": "a", "a": "c", "c": "d"}); got != "a=1,c=2,d=3" {
		t.Errorf("chain a: %s", got)
	}
	if got := patch(map[string]string{"d": "c", "c": "b", "a": "x"}); got != "x=1,b=2,c=3" {
		t.Errorf("chain d: %s", got)
	}
	// Two renames onto one key are a 409 and nothing changes.
	rec := e.call(owner, "PATCH", path, map[string]any{"rename": map[string]string{"x": "y", "b": "y"}})
	want(t, rec, http.StatusConflict)
	if got := patch(map[string]string{}); got != "x=1,b=2,c=3" {
		t.Errorf("after two renames onto one key: %s", got)
	}
	// A chain whose end hits a key that stays is a 409.
	want(t, e.call(owner, "PATCH", path, map[string]any{"rename": map[string]string{"x": "b", "b": "c"}}), http.StatusConflict)
	if got := patch(map[string]string{}); got != "x=1,b=2,c=3" {
		t.Errorf("after the refused chain: %s", got)
	}
}

func TestPatchVariablesSecretsAndScript(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	id := newEnvironment(t, e, owner, map[string]any{"name": "Staging"})
	path := "/api/environments/" + id + "/variables"
	want(t, e.call(owner, "PUT", path, []map[string]any{
		{"key": "tok", "value": "sk-1", "kind": "secret", "enabled": true},
		{"key": "plain", "value": "p", "enabled": true},
	}), http.StatusOK)
	var ct string
	e.scan(&ct, `SELECT ciphertext FROM env_vars WHERE env_id::text=$1 AND key='tok'`, id)

	// An empty value for an existing secret keeps it.
	vars := patchVars(t, e, owner, path, map[string]any{"secrets": map[string]string{"tok": ""}, "enabled": map[string]bool{"tok": false}})
	var kept string
	e.scan(&kept, `SELECT ciphertext FROM env_vars WHERE env_id::text=$1 AND key='tok'`, id)
	if kept != ct || !vars["tok"].HasValue || vars["tok"].Enabled {
		t.Errorf("keep: ciphertext %q (want %q), %+v", kept, ct, vars["tok"])
	}
	// An empty secret for a new key, or for a key that isn't a secret, is a 400.
	for _, key := range []string{"newsecret", "plain"} {
		rec := e.call(owner, "PATCH", path, map[string]any{"secrets": map[string]string{key: ""}})
		want(t, rec, http.StatusBadRequest)
	}
	if n := e.count(`SELECT count(*) FROM env_vars WHERE env_id::text=$1 AND (key='newsecret' OR kind='secret' AND ciphertext='')`, id); n != 0 {
		t.Errorf("%d empty secrets stored", n)
	}

	// script writes kind script; a key in two groups is a 400.
	vars = patchVars(t, e, owner, path, map[string]any{"script": map[string]string{"session": "abc", "plain": "q"}})
	if v := vars["session"]; v.Kind != "script" || v.Value != "abc" || !v.Enabled {
		t.Errorf("script: %+v", v)
	}
	if v := vars["plain"]; v.Kind != "script" || v.Value != "q" {
		t.Errorf("plain turned script: %+v", v)
	}
	rec := e.call(owner, "PATCH", path, map[string]any{"set": map[string]string{"x": "1"}, "script": map[string]string{"x": "2"}})
	want(t, rec, http.StatusBadRequest)
	if errorOf(rec) != "Variable x appears twice" {
		t.Errorf("error = %q", errorOf(rec))
	}
}

func TestPatchVariablesOrder(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	id := newEnvironment(t, e, owner, map[string]any{"name": "Staging"})
	path := "/api/environments/" + id + "/variables"
	keys := func(body map[string]any) string {
		t.Helper()
		var list []patchVar
		decode(t, e.call(owner, "PATCH", path, body), http.StatusOK, &list)
		got := []string{}
		for _, v := range list {
			got = append(got, v.Key)
		}
		return strings.Join(got, ",")
	}

	// New keys go last in the order "order" lists them, across set,
	// secrets and script.
	got := keys(map[string]any{
		"set":     map[string]string{"x": "1", "y": "2", "path": "/v1"},
		"script":  map[string]string{"base": "b"},
		"secrets": map[string]string{"tok": "sk-1"},
		"order":   []string{"x", "y", "tok", "base", "path"},
	})
	if got != "x,y,tok,base,path" {
		t.Errorf("new keys: %s, want x,y,tok,base,path", got)
	}
	// Existing keys keep their place whatever "order" says; keys not in
	// "order" follow the listed ones; names "order" lists that the patch
	// doesn't set are ignored.
	got = keys(map[string]any{
		"set":   map[string]string{"x": "10", "b2": "1", "a2": "1", "c2": "1"},
		"order": []string{"c2", "x", "gone", " c2 "},
	})
	if got != "x,y,tok,base,path,c2,a2,b2" {
		t.Errorf("mixed: %s, want x,y,tok,base,path,c2,a2,b2", got)
	}
	// Without "order" new keys still go last, sorted (the old behaviour).
	if got = keys(map[string]any{"set": map[string]string{"zz": "1", "aa": "1"}}); got != "x,y,tok,base,path,c2,a2,b2,aa,zz" {
		t.Errorf("no order: %s", got)
	}
}

func TestPatchVariablesNeedsEditRights(t *testing.T) {
	e, ws, owner := oneWorkspace(t)
	id := newEnvironment(t, e, owner, map[string]any{"name": "Staging"})
	viewer := e.user("victor")
	e.join(ws, "victor", "viewer")
	want(t, e.call(viewer, "PATCH", "/api/environments/"+id+"/variables", map[string]any{"set": map[string]string{"a": "1"}}), http.StatusForbidden)
}

func TestDeleteEnvironmentClearsPrefs(t *testing.T) {
	e, _, owner := oneWorkspace(t)
	id := newEnvironment(t, e, owner, map[string]any{"name": "Staging"})
	e.exec(`UPDATE users SET prefs = jsonb_build_object('activeEnvironmentId', $1::text, 'defaultEnvironmentId', $1::text, 'theme', 'dark') WHERE id = 'olivia'`, id)
	want(t, e.call(owner, "DELETE", "/api/environments/"+id, nil), http.StatusNoContent)
	if n := e.count(`SELECT count(*) FROM users WHERE id='olivia' AND prefs ? 'activeEnvironmentId' = false AND prefs ? 'defaultEnvironmentId' = false AND prefs->>'theme' = 'dark'`); n != 1 {
		t.Error("the deleted environment's prefs were not cleared, or other prefs were lost")
	}
}

// Issue #507: clearing your own history writes one history.cleared audit row
// with the workspace, the number of entries deleted and the caller's client.
func TestClearHistoryIsAudited(t *testing.T) {
	e, ws, owner := oneWorkspace(t)
	addHistory := func(n int) {
		for range n {
			e.exec(`INSERT INTO history (workspace_id, user_id, method, url) VALUES ($1, 'olivia', 'GET', 'https://example.test/')`, ws)
		}
	}
	// Someone else's entry stays and is not counted.
	e.user("noah")
	e.join(ws, "noah", "editor")
	e.exec(`INSERT INTO history (workspace_id, user_id, method, url) VALUES ($1, 'noah', 'GET', 'https://example.test/')`, ws)

	cleared := func(client string, entries int) int {
		return e.count(`SELECT count(*) FROM audit_events WHERE action = 'history.cleared' AND actor_kind = 'user' AND actor_id = 'olivia'
			AND workspace_id::text = $1 AND details->>'client' = $2 AND (details->>'entries')::int = $3`, ws, client, entries)
	}

	// Desktop session token, two entries.
	addHistory(2)
	want(t, e.call(owner, "DELETE", "/api/history", nil), http.StatusNoContent)
	if n := cleared("desktop", 2); n != 1 {
		t.Errorf("%d desktop history.cleared rows with entries=2, want 1", n)
	}
	if n := e.count(`SELECT count(*) FROM history WHERE workspace_id::text = $1`, ws); n != 1 {
		t.Errorf("%d history rows left, want noah's 1", n)
	}

	// Nothing left to clear still writes a row, with entries=0.
	want(t, e.call(owner, "DELETE", "/api/history", nil), http.StatusNoContent)
	if n := cleared("desktop", 0); n != 1 {
		t.Errorf("%d desktop history.cleared rows with entries=0, want 1", n)
	}

	// Browser cookie.
	e.exec(`INSERT INTO sessions (id_hash, user_id, id_token, expires_at) VALUES ($1, 'olivia', '', now() + interval '1 hour')`, hashToken("browser-cookie"))
	addHistory(1)
	want(t, e.call("", "DELETE", "/api/history", nil, "Cookie: "+sessionCookie+"=browser-cookie", "X-Requested-With: requara"), http.StatusNoContent)
	if n := cleared("web", 1); n != 1 {
		t.Errorf("%d web history.cleared rows, want 1", n)
	}

	// requara-cli mcp with an API key.
	key := "rk_test_clear_history"
	e.exec(`INSERT INTO api_keys (user_id, name, prefix, last4, hash, scopes) VALUES ('olivia', 'mcp', 'rk_test', 'xxxx', $1, '{"full access"}')`, hashToken(key))
	e.exec(`UPDATE users SET prefs = prefs || '{"mcpAccess": true}' WHERE id = 'olivia'`)
	addHistory(3)
	before := e.count(`SELECT count(*) FROM audit_events`)
	want(t, e.call(key, "DELETE", "/api/history", nil, "X-Requara-Client: mcp"), http.StatusNoContent)
	if n := cleared("mcp", 3); n != 1 {
		t.Errorf("%d mcp history.cleared rows, want 1", n)
	}
	// Issue #525: the MCP path writes exactly one audit row, not a second mcp.* row.
	if n := e.count(`SELECT count(*) FROM audit_events`) - before; n != 1 {
		t.Errorf("the mcp clear wrote %d audit rows, want 1", n)
	}

	// The same API key used directly, without the mcp header.
	addHistory(1)
	want(t, e.call(key, "DELETE", "/api/history", nil), http.StatusNoContent)
	if n := cleared("api", 1); n != 1 {
		t.Errorf("%d api history.cleared rows, want 1", n)
	}

	if n := e.count(`SELECT count(*) FROM audit_events WHERE action = 'history.cleared'`); n != 5 {
		t.Errorf("%d history.cleared rows in all, want 5", n)
	}
}
