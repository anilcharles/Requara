// Package seed creates the demo "Fieldline Logistics" workspace on the first
// start of a dev server (REQUARA_ENV=dev; installs start empty): six APIs
// (Shipments API with unpublished changes), saved requests, environments with
// OpenBao-encrypted secrets, and mock servers so Send works out of the box.
// The workspace has auto-join off, like any workspace an admin creates; the
// instance admins are invited to it as owners.
package seed

import (
	"context"
	_ "embed"
	"encoding/json"
	"fmt"
	"strings"

	"github.com/anilcharles/requara/server/api/internal/bao"
	"github.com/anilcharles/requara/server/api/internal/spec"
	"github.com/getkin/kin-openapi/openapi3"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

//go:embed specs/shipments.yaml
var shipmentsYAML []byte

// Slug is the demo workspace's slug. A database that has it, or the demo
// from before the rename (acme-payments), is not seeded again.
const Slug = "fieldline-logistics"

type Syncer func(ctx context.Context, tx pgx.Tx, ws, apiID string, doc *openapi3.T, urlPrefix string) error

// Invite invites emails to the demo workspace as owners, unless they are
// members of it or invited already; the invite turns into a membership at
// their first sign-in. It does nothing when the database has no demo. A dev
// server calls it on every start with REQUARA_DEV_DEMO_INVITES, so people of
// a second dev realm (dev/fieldline.env) find the demo too, also in a
// database that was seeded before they were listed.
func Invite(ctx context.Context, db *pgxpool.Pool, emails []string) error {
	if len(emails) == 0 {
		return nil
	}
	_, err := db.Exec(ctx, `
		INSERT INTO invites (workspace_id, email, role)
		SELECT w.id, lower(e), 'owner' FROM workspaces w, unnest($2::text[]) AS e
		WHERE w.slug = $1 AND NOT EXISTS (
			SELECT 1 FROM members m JOIN users u ON u.id = m.user_id
			WHERE m.workspace_id = w.id AND lower(u.email) = lower(e))
		ON CONFLICT (workspace_id, email) DO NOTHING`, Slug, emails)
	return err
}

// Run seeds the demo workspace unless the database has it. owners (the
// instance admins' emails) are invited to it as owners, so the people who
// run a dev server find it after signing in; nobody else joins it.
func Run(ctx context.Context, db *pgxpool.Pool, b *bao.Client, publicURL string, owners []string, sync Syncer) error {
	var exists bool
	if err := db.QueryRow(ctx, `SELECT EXISTS (SELECT 1 FROM workspaces WHERE slug IN ($1, 'acme-payments'))`, Slug).Scan(&exists); err != nil || exists {
		return err
	}
	tx, err := db.Begin(ctx)
	if err != nil {
		return err
	}
	defer tx.Rollback(ctx)
	var ws string
	if err := tx.QueryRow(ctx, `INSERT INTO workspaces (name, slug, auto_join) VALUES ('Fieldline Logistics', $1, false) RETURNING id`, Slug).Scan(&ws); err != nil {
		return err
	}
	for _, email := range owners {
		if _, err := tx.Exec(ctx, `INSERT INTO invites (workspace_id, email, role) VALUES ($1, lower($2), 'owner')
			ON CONFLICT (workspace_id, email) DO NOTHING`, ws, email); err != nil {
			return err
		}
	}

	// --- Shipments API: published v2.4.0 plus unpublished v2.5.0 changes ---
	pub, err := spec.Parse(shipmentsYAML)
	if err != nil {
		return fmt.Errorf("shipments spec: %w", err)
	}
	draft, _ := spec.Parse(shipmentsYAML)
	addDraftChanges(draft)
	shipments, err := insertAPI(ctx, tx, ws, "Shipments API", "shipments-api", "Book shipments, print labels and schedule pickups", "Shipping",
		"published", "v2.4.0", draft, pub)
	if err != nil {
		return err
	}
	if err := sync(ctx, tx, ws, shipments, pub, "{{base_url}}"); err != nil {
		return err
	}
	if err := customizeCreateShipment(ctx, tx, shipments); err != nil {
		return err
	}

	// --- the rest of the catalog ---
	type small struct {
		name, slug, desc, owner, status, version, varName string
		ops                                               []op
	}
	others := []small{
		{"Tracking API", "tracking-api", "Shipment status and scan events", "Platform", "published", "v1.9.2", "tracking_url", trackingOps},
		{"Notifications", "notifications", "Delivery emails, SMS and push", "Customer care", "published", "v3.1.0", "notifications_url", notificationOps},
		{"Webhooks", "webhooks", "Event subscriptions and delivery logs", "Shipping", "published", "v2.0.0", "webhooks_url", webhookOps},
		{"Warehouse API", "warehouse-api", "Stock levels and pick lists", "Fulfilment", "draft", "v0.7.0", "warehouse_url", warehouseOps},
		{"Reports API", "reports-api", "CSV and scheduled delivery reports", "Operations", "deprecated", "v1.0.3", "reports_url", reportOps},
	}
	ids := map[string]string{"shipments-api": shipments}
	for _, o := range others {
		doc := build(o.name, o.version, "https://api.fieldline.example", o.ops)
		var published *openapi3.T
		if o.status != "draft" {
			published = doc
		}
		id, err := insertAPI(ctx, tx, ws, o.name, o.slug, o.desc, o.owner, o.status, o.version, doc, published)
		if err != nil {
			return err
		}
		ids[o.slug] = id
		if err := sync(ctx, tx, ws, id, doc, "{{"+o.varName+"}}"); err != nil {
			return err
		}
	}

	// --- mock servers ---
	for _, m := range []struct {
		api, name, slug string
		enabled         bool
		latency         int
	}{
		{"shipments-api", "Shipments sandbox", "shipments-sandbox", true, 120},
		{"tracking-api", "Tracking local", "tracking-local", true, 40},
		{"webhooks", "Webhooks replay", "webhooks-replay", false, 0},
	} {
		if _, err := tx.Exec(ctx, `INSERT INTO mock_servers (workspace_id, api_id, name, slug, enabled, latency_ms) VALUES ($1,$2,$3,$4,$5,$6)`,
			ws, ids[m.api], m.name, m.slug, m.enabled, m.latency); err != nil {
			return err
		}
	}

	// --- environments; secrets are encrypted by OpenBao Transit ---
	mock := func(slug string) string { return publicURL + "/mock/" + slug }
	type v struct{ key, value, kind string }
	envs := []struct {
		name, color string
		global      bool
		vars        []v
	}{
		{"Production", "#52C41A", false, []v{
			{"base_url", mock("shipments-sandbox"), "default"},
			{"tracking_url", mock("tracking-local"), "default"},
			{"webhooks_url", mock("webhooks-replay"), "default"},
			{"notifications_url", "https://api.fieldline.example", "default"},
			{"warehouse_url", "https://api.fieldline.example", "default"},
			{"reports_url", "https://api.fieldline.example", "default"},
			{"secret_key", "demo-live-secret-not-a-real-key", "secret"},
			{"location_id", "loc_Rtd01", "default"},
			{"webhook_secret", "demo-webhook-secret-not-real", "secret"},
			{"timeout_ms", "30000", "default"},
		}},
		{"Staging", "#FAAD14", false, []v{
			{"base_url", mock("shipments-sandbox"), "default"},
			{"tracking_url", mock("tracking-local"), "default"},
			{"secret_key", "demo-staging-secret-not-a-real-key", "secret"},
			{"location_id", "loc_Stg01", "default"},
		}},
		{"Local", "#BFBFBF", false, []v{
			{"base_url", "http://localhost:4010", "default"},
			{"tracking_url", "http://localhost:4011", "default"},
			{"secret_key", "demo-local-secret", "secret"},
			{"location_id", "loc_Local01", "default"},
		}},
		{"Globals", "#BFBFBF", true, []v{
			{"fieldline_version", "2026-10-01", "default"},
		}},
	}
	for i, e := range envs {
		var envID string
		if err := tx.QueryRow(ctx, `INSERT INTO environments (workspace_id, name, color, is_global, sort) VALUES ($1,$2,$3,$4,$5) RETURNING id`,
			ws, e.name, e.color, e.global, i).Scan(&envID); err != nil {
			return err
		}
		for j, x := range e.vars {
			value, ct := x.value, ""
			if x.kind == "secret" {
				if ct, err = b.Encrypt(ctx, "ws-"+ws, x.value); err != nil {
					return err
				}
				value = ""
			}
			if _, err := tx.Exec(ctx, `INSERT INTO env_vars (env_id, key, value, ciphertext, kind, sort) VALUES ($1,$2,$3,$4,$5,$6)`,
				envID, x.key, value, ct, x.kind, j); err != nil {
				return err
			}
		}
	}
	return tx.Commit(ctx)
}

func insertAPI(ctx context.Context, tx pgx.Tx, ws, name, slug, desc, owner, status, version string, draft, published *openapi3.T) (string, error) {
	draftJSON, err := spec.ToJSON(draft)
	if err != nil {
		return "", err
	}
	current := ""
	if published != nil {
		current = version
	}
	draftVersion := version
	if published != nil && name == "Shipments API" {
		draftVersion = "v2.5.0"
	}
	var id string
	if err := tx.QueryRow(ctx, `
		INSERT INTO apis (workspace_id, name, slug, description, owner, status, base_url, current_version, draft_spec, draft_version)
		VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) RETURNING id`,
		ws, name, slug, desc, owner, status, spec.BaseURL(draft), current, draftJSON, draftVersion).Scan(&id); err != nil {
		return "", err
	}
	if published != nil {
		pubJSON, _ := spec.ToJSON(published)
		if _, err := tx.Exec(ctx, `INSERT INTO api_versions (api_id, version, spec) VALUES ($1,$2,$3)`, id, version, pubJSON); err != nil {
			return "", err
		}
	}
	return id, nil
}

// addDraftChanges makes the three unpublished changes shown in the design.
func addDraftChanges(doc *openapi3.T) {
	sc := doc.Components.Schemas["ShipmentCreate"].Value
	signature := openapi3.NewBoolSchema()
	signature.Description = "Ask for a signature on delivery. Defaults to false"
	signature.Example = true
	sc.Properties["signature_required"] = openapi3.NewSchemaRef("", signature)
	sc.Extensions["x-order"] = []any{"service", "weight_grams", "origin", "destination", "signature_required", "reference", "metadata"}
	op := doc.Paths.Value("/v2/shipments").Post
	expand := openapi3.NewQueryParameter("expand[]").WithSchema(openapi3.NewStringSchema().WithEnum("label"))
	expand.Description = "Inline related objects in the response"
	op.Parameters = append(op.Parameters, &openapi3.ParameterRef{Value: expand})
	desc := "The destination can't be delivered to"
	undeliverable := &openapi3.Response{Description: &desc, Content: openapi3.NewContentWithJSONSchemaRef(
		openapi3.NewSchemaRef("#/components/schemas/Problem", doc.Components.Schemas["Problem"].Value))}
	undeliverable.Content["application/json"].Example = map[string]any{
		"type": "https://docs.fieldline.example/errors/undeliverable", "title": "Address not deliverable", "status": 422, "detail": "unknown_postcode",
	}
	op.Responses.Set("422", &openapi3.ResponseRef{Value: undeliverable})
	op.Description = "Books a shipment from one of your locations to a destination address. Pass signature_required: true for parcels that need a signature on delivery."
	doc.Info.Version = "2.5.0"
}

func customizeCreateShipment(ctx context.Context, tx pgx.Tx, apiID string) error {
	headers, _ := json.Marshal([]map[string]any{
		{"key": "Content-Type", "value": "application/json", "enabled": true},
		{"key": "Idempotency-Key", "value": "{{$uuid}}", "description": "New value on every send", "enabled": true},
		{"key": "Fieldline-Version", "value": "{{fieldline_version}}", "description": "Pins the API version", "enabled": true},
		{"key": "Accept", "value": "application/json", "enabled": true},
	})
	params, _ := json.Marshal([]map[string]any{
		{"key": "expand[]", "value": "label", "description": "Inline the shipping label", "enabled": true},
		{"key": "idempotent", "value": "true", "description": "Retry safely on network errors", "enabled": true},
		{"key": "livemode", "value": "false", "description": "Ignored by this endpoint", "enabled": false},
	})
	body := strings.TrimSpace(`
{
  "service": "express",
  "weight_grams": 4200,
  "origin": "{{location_id}}",
  "destination": {
    "name": "Jo Park",
    "street": "Coolsingel 40",
    "postcode": "3011 AB",
    "city": "Rotterdam",
    "country": "NL"
  },
  "reference": "Order 1042",
  "metadata": {
    "order_id": "ord_8Kx2Lm",
    "channel": "web"
  }
}`)
	tests := `test("returns 201", () => expect(res.status).toBe(201));
test("is booked", () => expect(res.json.status).toBe("booked"));
test("weight matches", () => expect(res.json.weight_grams).toBe(4200));
test("under 500 ms", () => expect(res.time).toBeLessThan(500));

env.set("shipment_id", res.json.id);`
	_, err := tx.Exec(ctx, `UPDATE requests SET headers=$2, params=$3, body=$4, body_mode='json', post_script=$5, sort=-1
		WHERE api_id=$1 AND operation_key='POST /v2/shipments'`, apiID, headers, params, body, tests)
	return err
}

// ----- small generated specs -----

type op struct {
	method, path, summary, tag string
	body                       map[string]any // request example (nil = no body)
	resp                       map[string]any // 2xx example
}

var trackingOps = []op{
	{"GET", "/v1/trackers/{id}", "Retrieve a tracker", "Trackers", nil, map[string]any{"id": "FL482093311NL", "status": "in_transit", "eta": "2026-12-09"}},
	{"GET", "/v1/trackers/{id}/events", "List scan events", "Trackers", nil, map[string]any{"data": []any{map[string]any{"at": "Rotterdam hub", "event": "sorted"}}}},
	{"POST", "/v1/trackers", "Create a tracker", "Trackers", map[string]any{"tracking_number": "FL482093311NL", "notify": true}, map[string]any{"id": "FL482093311NL", "status": "booked"}},
	{"POST", "/v1/proof_of_delivery", "Request proof of delivery", "Proof of delivery", map[string]any{"tracking_number": "FL482093311NL"}, map[string]any{"id": "pod_Qx81", "status": "pending"}},
	{"GET", "/v1/proof_of_delivery/{id}", "Retrieve proof of delivery", "Proof of delivery", nil, map[string]any{"id": "pod_Qx81", "signed_by": "J. Park"}},
}
var notificationOps = []op{
	{"POST", "/v3/messages", "Send a message", "Messages", map[string]any{"channel": "email", "to": "jo@example.com", "template": "out_for_delivery"}, map[string]any{"id": "msg_91aZ", "status": "queued"}},
	{"GET", "/v3/messages/{id}", "Retrieve a message", "Messages", nil, map[string]any{"id": "msg_91aZ", "status": "delivered"}},
	{"GET", "/v3/templates", "List templates", "Templates", nil, map[string]any{"data": []any{map[string]any{"id": "out_for_delivery", "channel": "email"}}}},
}
var webhookOps = []op{
	{"POST", "/v2/webhook_endpoints", "Create an endpoint", "Endpoints", map[string]any{"url": "https://example.com/hooks", "events": []any{"shipment.delivered"}}, map[string]any{"id": "we_12Lm", "url": "https://example.com/hooks"}},
	{"GET", "/v2/webhook_endpoints", "List endpoints", "Endpoints", nil, map[string]any{"data": []any{}}},
	{"GET", "/v2/deliveries", "List deliveries", "Deliveries", nil, map[string]any{"data": []any{map[string]any{"id": "dlv_8Kq", "status": 200}}}},
}
var warehouseOps = []op{
	{"POST", "/v1/pick_lists", "Create a pick list", "Pick lists", map[string]any{"location": "loc_Rtd01", "orders": []any{"ord_8Kx2Lm"}}, map[string]any{"id": "pl_1", "lines": 3}},
	{"GET", "/v1/stock/{id}", "Get a stock level", "Stock", nil, map[string]any{"sku": "BOX-M", "on_hand": 420}},
}
var reportOps = []op{
	{"POST", "/v1/exports", "Create an export", "Exports", map[string]any{"type": "deliveries", "format": "csv"}, map[string]any{"id": "exp_3", "status": "pending"}},
	{"GET", "/v1/exports/{id}", "Retrieve an export", "Exports", nil, map[string]any{"id": "exp_3", "status": "ready"}},
}

func schemaOf(v any) *openapi3.Schema {
	switch x := v.(type) {
	case map[string]any:
		s := openapi3.NewObjectSchema()
		for k, val := range x {
			s.Properties[k] = openapi3.NewSchemaRef("", schemaOf(val))
		}
		return s
	case []any:
		item := openapi3.NewStringSchema()
		if len(x) > 0 {
			item = schemaOf(x[0])
		}
		return openapi3.NewArraySchema().WithItems(item)
	case int, float64:
		return openapi3.NewIntegerSchema()
	case bool:
		return openapi3.NewBoolSchema()
	default:
		return openapi3.NewStringSchema()
	}
}

func build(title, version, server string, ops []op) *openapi3.T {
	doc := spec.Blank(title, version, server)
	seen := map[string]bool{}
	for _, o := range ops {
		if !seen[o.tag] {
			doc.Tags = append(doc.Tags, &openapi3.Tag{Name: o.tag})
			seen[o.tag] = true
		}
		item := doc.Paths.Value(o.path)
		if item == nil {
			item = &openapi3.PathItem{}
			if strings.Contains(o.path, "{id}") {
				item.Parameters = openapi3.Parameters{{Value: openapi3.NewPathParameter("id").WithSchema(openapi3.NewStringSchema())}}
			}
			doc.Paths.Set(o.path, item)
		}
		code := 200
		operation := &openapi3.Operation{Tags: []string{o.tag}, Summary: o.summary, OperationID: camel(o.summary)}
		if o.body != nil {
			code = 201
			mt := openapi3.NewMediaType().WithSchema(schemaOf(o.body))
			mt.Example = o.body
			operation.RequestBody = &openapi3.RequestBodyRef{Value: &openapi3.RequestBody{Required: true, Content: openapi3.Content{"application/json": mt}}}
		}
		desc := "OK"
		mt := openapi3.NewMediaType().WithSchema(schemaOf(o.resp))
		mt.Example = o.resp
		operation.Responses = openapi3.NewResponses(openapi3.WithStatus(code, &openapi3.ResponseRef{Value: &openapi3.Response{
			Description: &desc, Content: openapi3.Content{"application/json": mt},
		}}))
		item.SetOperation(o.method, operation)
	}
	return doc
}

func camel(s string) string {
	parts := strings.Fields(strings.ToLower(s))
	for i := 1; i < len(parts); i++ {
		parts[i] = strings.ToUpper(parts[i][:1]) + parts[i][1:]
	}
	return strings.Join(parts, "")
}
