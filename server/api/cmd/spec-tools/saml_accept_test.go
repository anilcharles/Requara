package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/anilcharles/requara/server/api/internal/auth"
	"github.com/anilcharles/requara/server/api/internal/config"
)

// fixtureProvider is the test identity provider configured by its certificate
// and SSO URL, with no attribute lists (so the defaults apply).
func fixtureProvider(t *testing.T) map[string]any {
	cert, err := os.ReadFile("testdata/saml/idp-cert.pem")
	if err != nil {
		t.Fatal(err)
	}
	return map[string]any{
		"id": "corp", "name": "Corp SSO", "frontend": "https://requara.test", "trustEmail": true,
		"ssoUrl": "https://idp.example/sso", "idpEntityId": "https://idp.example", "idpCert": string(cert),
		// The caller sends the lists it has defaulted (the Rust config does this).
		"emailAttrs": defaultList(config.SAMLDefaultEmailAttrs), "nameAttrs": defaultList(config.SAMLDefaultNameAttrs),
		"groupsAttrs": defaultList(config.SAMLDefaultGroupsAttrs),
	}
}

// defaultList splits a default attribute list written as the config does.
func defaultList(s string) []string {
	return strings.FieldsFunc(s, func(r rune) bool { return r == ',' || r == ' ' })
}

func finish(t *testing.T, provider map[string]any, form string, requestID string) (samlClaimsOut, error) {
	t.Helper()
	at, err := time.Parse(time.RFC3339, fixtureNow)
	if err != nil {
		t.Fatal(err)
	}
	prev := finishOptions
	finishOptions = func(o *auth.SAMLOptions) { o.Now = at }
	defer func() { finishOptions = prev }()
	in, _ := json.Marshal(map[string]any{"provider": provider, "requestId": requestID, "form": form})
	var out bytes.Buffer
	err = run([]string{"saml-finish"}, bytes.NewReader(in), &out)
	var cl samlClaimsOut
	if err == nil {
		if e := json.Unmarshal(out.Bytes(), &cl); e != nil {
			t.Fatal(e)
		}
	}
	return cl, err
}

func readFixture(t *testing.T, name string) string {
	t.Helper()
	raw, err := os.ReadFile("testdata/saml/" + name)
	if err != nil {
		t.Fatal(err)
	}
	return string(raw)
}

func TestSAMLFinishAcceptsResponseFromTheIdentityProvider(t *testing.T) {
	cl, err := finish(t, fixtureProvider(t), readFixture(t, "response-signed.form"), fixtureRequestID)
	if err != nil {
		t.Fatalf("rejected: %v", err)
	}
	if cl.Subject != "ana@acme.com" || cl.Email != "ana@acme.com" || cl.Name != "Ana Lima" || !cl.EmailVerified {
		t.Fatalf("claims: %+v", cl)
	}
	if strings.Join(cl.Groups, ",") != "requara-admin,eng" {
		t.Fatalf("groups: %v", cl.Groups)
	}
}

func TestSAMLFinishRejectsResponseFromAnotherKey(t *testing.T) {
	_, err := finish(t, fixtureProvider(t), readFixture(t, "response-other-signer.form"), fixtureRequestID)
	if err == nil {
		t.Fatal("accepted a response signed by a key that is not the identity provider's")
	}
	if !strings.Contains(err.Error(), "Could not verify certificate against trusted certs") {
		t.Fatalf("refused for the wrong reason: %v", err)
	}
}

func TestSAMLFinishRejectsTamperedResponse(t *testing.T) {
	_, err := finish(t, fixtureProvider(t), readFixture(t, "response-tampered.form"), fixtureRequestID)
	if err == nil {
		t.Fatal("accepted a response changed after signing")
	}
	if !strings.Contains(err.Error(), "Signature could not be verified") {
		t.Fatalf("refused for the wrong reason: %v", err)
	}
}

func TestSAMLFinishRejectsWrongRequestID(t *testing.T) {
	_, err := finish(t, fixtureProvider(t), readFixture(t, "response-signed.form"), "req-other")
	if err == nil {
		t.Fatal("accepted a response to another request")
	}
	if !strings.Contains(err.Error(), "does not match any of the possible request IDs") {
		t.Fatalf("refused for the wrong reason: %v", err)
	}
}

func TestSAMLFinishUsesMetadataTheCallerHas(t *testing.T) {
	// The metadata URL is unreachable: the sign-in works only if the caller's
	// copy of the metadata is used, as the Rust server does with a cached copy.
	md := readFixture(t, "idp-metadata.xml")
	provider := map[string]any{
		"id": "corp", "name": "Corp SSO", "frontend": "https://requara.test", "trustEmail": true,
		"metadataUrl": "https://127.0.0.1:1/metadata", "idpMetadataXml": md,
	}
	if _, err := finish(t, provider, readFixture(t, "response-signed.form"), fixtureRequestID); err != nil {
		t.Fatalf("rejected with cached metadata: %v", err)
	}
	delete(provider, "idpMetadataXml")
	if _, err := finish(t, provider, readFixture(t, "response-signed.form"), fixtureRequestID); err == nil {
		t.Fatal("expected the unreachable metadata URL to fail without the cached copy")
	}
}

func TestSAMLRefusesMetadataThatIsNotTheConfiguredTrustAnchor(t *testing.T) {
	// A provider set up by certificate has no metadata URL or file, so
	// metadata passed in must not replace its certificate.
	provider := fixtureProvider(t)
	provider["idpMetadataXml"] = readFixture(t, "idp-metadata.xml")
	if _, err := finish(t, provider, readFixture(t, "response-signed.form"), fixtureRequestID); err == nil {
		t.Fatal("used metadata passed in for a provider with no metadata URL or file")
	}
}

func TestSAMLIdPMetadataFromFile(t *testing.T) {
	in, _ := json.Marshal(map[string]any{"id": "corp", "metadataFile": "testdata/saml/idp-metadata.xml"})
	var out bytes.Buffer
	if err := run([]string{"saml-idp-metadata"}, bytes.NewReader(in), &out); err != nil {
		t.Fatal(err)
	}
	if out.String() != readFixture(t, "idp-metadata.xml") {
		t.Fatal("metadata file not returned as it is")
	}
}

// The Rust caller reads roles and groups as lists: an accepted response writes
// [] for an empty list, never null.
func TestSAMLFinishWritesListsAsArrays(t *testing.T) {
	at, err := time.Parse(time.RFC3339, fixtureNow)
	if err != nil {
		t.Fatal(err)
	}
	prev := finishOptions
	finishOptions = func(o *auth.SAMLOptions) { o.Now = at }
	defer func() { finishOptions = prev }()
	// A provider with no group attribute configured: groups come out empty.
	provider := fixtureProvider(t)
	provider["groupsAttrs"] = []string{"nope"}
	in, _ := json.Marshal(map[string]any{"provider": provider, "requestId": fixtureRequestID, "form": readFixture(t, "response-signed.form")})
	var out bytes.Buffer
	if err := run([]string{"saml-finish"}, bytes.NewReader(in), &out); err != nil {
		t.Fatalf("rejected: %v", err)
	}
	if !strings.Contains(out.String(), `"roles":[]`) || !strings.Contains(out.String(), `"groups":[]`) {
		t.Fatalf("lists not written as arrays: %s", out.String())
	}
}

// A response from a key the identity provider does not own is refused with the
// stable code the Rust caller retries on.
func TestSAMLRefusalCarriesTheUntrustedCertCode(t *testing.T) {
	_, err := finish(t, fixtureProvider(t), readFixture(t, "response-other-signer.form"), fixtureRequestID)
	var se *samlError
	if !errors.As(err, &se) || se.Code != "untrusted_cert" {
		t.Fatalf("want code untrusted_cert, got %v", err)
	}
}

// An empty attribute list stays empty: a provider that maps no groups grants no
// roles from the groups attribute, whatever the defaults are.
func TestSAMLEmptyGroupsListMapsNoGroups(t *testing.T) {
	at, err := time.Parse(time.RFC3339, fixtureNow)
	if err != nil {
		t.Fatal(err)
	}
	prev := finishOptions
	finishOptions = func(o *auth.SAMLOptions) { o.Now = at }
	defer func() { finishOptions = prev }()
	provider := fixtureProvider(t)
	provider["groupsAttrs"] = []string{}
	in, _ := json.Marshal(map[string]any{"provider": provider, "requestId": fixtureRequestID, "form": readFixture(t, "response-signed.form")})
	var out bytes.Buffer
	if err := run([]string{"saml-finish"}, bytes.NewReader(in), &out); err != nil {
		t.Fatalf("rejected: %v", err)
	}
	if strings.Contains(out.String(), "requara-admin") {
		t.Fatalf("groups mapped although the list is empty: %s", out.String())
	}
}
