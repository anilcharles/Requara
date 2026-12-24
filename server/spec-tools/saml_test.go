package main

import (
	"bytes"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/base64"
	"encoding/json"
	"encoding/pem"
	"math/big"
	"net/url"
	"strings"
	"testing"
	"time"
)

// idpCertPEM makes a self-signed certificate for a test identity provider.
func idpCertPEM(t *testing.T) string {
	t.Helper()
	key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	tmpl := &x509.Certificate{
		SerialNumber: big.NewInt(1),
		Subject:      pkix.Name{CommonName: "test idp"},
		NotBefore:    time.Now().Add(-time.Hour),
		NotAfter:     time.Now().Add(24 * time.Hour),
	}
	der, err := x509.CreateCertificate(rand.Reader, tmpl, tmpl, &key.PublicKey, key)
	if err != nil {
		t.Fatal(err)
	}
	return string(pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: der}))
}

func testProvider(t *testing.T) map[string]any {
	return map[string]any{
		"id": "corp", "name": "Corp SSO", "frontend": "https://requara.test", "trustEmail": true,
		"ssoUrl": "https://idp.example/sso", "idpEntityId": "https://idp.example",
		"idpCert": idpCertPEM(t), "emailAttrs": []string{"email"}, "groupsAttrs": []string{"groups"},
	}
}

func TestSAMLAuthnBuildsRedirect(t *testing.T) {
	in, _ := json.Marshal(map[string]any{"provider": testProvider(t), "relayState": "relay-1"})
	var out bytes.Buffer
	if err := run([]string{"saml-authn"}, bytes.NewReader(in), &out); err != nil {
		t.Fatal(err)
	}
	var res samlAuthnOutput
	if err := json.Unmarshal(out.Bytes(), &res); err != nil {
		t.Fatal(err)
	}
	if res.RequestID == "" {
		t.Fatal("no request ID")
	}
	u, err := url.Parse(res.URL)
	if err != nil {
		t.Fatal(err)
	}
	if u.Scheme+"://"+u.Host+u.Path != "https://idp.example/sso" || u.Query().Get("RelayState") != "relay-1" || u.Query().Get("SAMLRequest") == "" {
		t.Fatalf("redirect: %s", res.URL)
	}
}

func TestSAMLFinishRefusesWithoutRequestID(t *testing.T) {
	in, _ := json.Marshal(map[string]any{"provider": testProvider(t), "requestId": "", "form": "SAMLResponse=x&RelayState=y"})
	var out bytes.Buffer
	if err := run([]string{"saml-finish"}, bytes.NewReader(in), &out); err == nil {
		t.Fatalf("accepted an unsolicited response: %s", out.String())
	}
}

func TestSAMLFinishRefusesUnsignedResponse(t *testing.T) {
	unsigned := `<samlp:Response xmlns:samlp="urn:oasis:names:tc:SAML:2.0:protocol" xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion" ID="r1" InResponseTo="req-1" Version="2.0" IssueInstant="2026-12-11T10:00:00Z" Destination="https://requara.test/auth/saml/corp/acs"><saml:Issuer>https://idp.example</saml:Issuer><samlp:Status><samlp:StatusCode Value="urn:oasis:names:tc:SAML:2.0:status:Success"/></samlp:Status></samlp:Response>`
	form := url.Values{"SAMLResponse": {base64.StdEncoding.EncodeToString([]byte(unsigned))}, "RelayState": {"relay-1"}}
	in, _ := json.Marshal(map[string]any{"provider": testProvider(t), "requestId": "req-1", "form": form.Encode()})
	var out bytes.Buffer
	if err := run([]string{"saml-finish"}, bytes.NewReader(in), &out); err == nil {
		t.Fatalf("accepted an unsigned response: %s", out.String())
	}
}

func TestSAMLMetadataNamesTheProvider(t *testing.T) {
	in, _ := json.Marshal(testProvider(t))
	var out bytes.Buffer
	if err := run([]string{"saml-metadata"}, bytes.NewReader(in), &out); err != nil {
		t.Fatal(err)
	}
	if !strings.HasPrefix(out.String(), "<?xml") || !strings.Contains(out.String(), "https://requara.test/auth/saml/corp/metadata") {
		t.Fatalf("metadata: %s", out.String())
	}
}
