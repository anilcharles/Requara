package main

import (
	"crypto/rand"
	"crypto/rsa"
	"crypto/tls"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/base64"
	"encoding/pem"
	"encoding/xml"
	"math/big"
	"net/url"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/beevik/etree"
	"github.com/crewjam/saml"
	dsig "github.com/russellhaering/goxmldsig"
)

// The SAML fixtures in testdata/saml: a test identity provider (idp-*), a second
// key that is not the identity provider's (other-*), its metadata, and three
// posted responses. The key files are throwaway test keys, for these fixtures only.
//
// They are made once, with SAML_WRITE_FIXTURES=1 go test -run TestWriteSAMLFixtures ./cmd/spec-tools/
// The responses are valid at fixtureNow (see saml_accept_test.go), not at the real time.

const (
	fixtureNow       = "2026-12-11T10:01:00Z"
	fixtureRequestID = "req-fixture"
	fixtureACS       = "https://requara.test/auth/saml/corp/acs"
	fixtureSP        = "https://requara.test/auth/saml/corp/metadata"
	fixtureIdP       = "https://idp.example"
	fixtureSSO       = "https://idp.example/sso"
)

const fixtureResponse = `<samlp:Response xmlns:samlp="urn:oasis:names:tc:SAML:2.0:protocol" xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion" ID="_resp1" Version="2.0" IssueInstant="2026-12-11T10:00:00Z" Destination="` + fixtureACS + `" InResponseTo="` + fixtureRequestID + `"><saml:Issuer>` + fixtureIdP + `</saml:Issuer><samlp:Status><samlp:StatusCode Value="urn:oasis:names:tc:SAML:2.0:status:Success"/></samlp:Status></samlp:Response>`

const fixtureAssertion = `<saml:Assertion xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion" ID="_assert1" Version="2.0" IssueInstant="2026-12-11T10:00:00Z"><saml:Issuer>` + fixtureIdP + `</saml:Issuer><saml:Subject><saml:NameID Format="urn:oasis:names:tc:SAML:1.1:nameid-format:emailAddress">ana@acme.com</saml:NameID><saml:SubjectConfirmation Method="urn:oasis:names:tc:SAML:2.0:cm:bearer"><saml:SubjectConfirmationData NotOnOrAfter="2026-12-11T10:05:00Z" Recipient="` + fixtureACS + `" InResponseTo="` + fixtureRequestID + `"/></saml:SubjectConfirmation></saml:Subject><saml:Conditions NotBefore="2026-12-11T09:59:00Z" NotOnOrAfter="2026-12-11T10:05:00Z"><saml:AudienceRestriction><saml:Audience>` + fixtureSP + `</saml:Audience></saml:AudienceRestriction></saml:Conditions><saml:AuthnStatement AuthnInstant="2026-12-11T10:00:00Z"><saml:AuthnContext><saml:AuthnContextClassRef>urn:oasis:names:tc:SAML:2.0:ac:classes:PasswordProtectedTransport</saml:AuthnContextClassRef></saml:AuthnContext></saml:AuthnStatement><saml:AttributeStatement><saml:Attribute Name="email"><saml:AttributeValue>ana@acme.com</saml:AttributeValue></saml:Attribute><saml:Attribute Name="displayName"><saml:AttributeValue>Ana Lima</saml:AttributeValue></saml:Attribute><saml:Attribute Name="groups"><saml:AttributeValue>requara-admin</saml:AttributeValue><saml:AttributeValue>eng</saml:AttributeValue></saml:Attribute></saml:AttributeStatement></saml:Assertion>`

func fixtureKey(t *testing.T, cn string) (*rsa.PrivateKey, []byte) {
	t.Helper()
	key, err := rsa.GenerateKey(rand.Reader, 2048)
	if err != nil {
		t.Fatal(err)
	}
	tmpl := &x509.Certificate{
		SerialNumber: big.NewInt(1),
		Subject:      pkix.Name{CommonName: cn},
		NotBefore:    time.Date(2026, 1, 1, 0, 0, 0, 0, time.UTC),
		NotAfter:     time.Date(2099, 1, 1, 0, 0, 0, 0, time.UTC),
	}
	der, err := x509.CreateCertificate(rand.Reader, tmpl, tmpl, &key.PublicKey, key)
	if err != nil {
		t.Fatal(err)
	}
	return key, der
}

// signedResponse builds the response with its assertion inside, then signs the
// assertion where it sits, so the namespaces a verifier sees are the same ones
// that were signed. This is how an identity provider does it.
func signedResponse(t *testing.T, key *rsa.PrivateKey, der []byte) string {
	t.Helper()
	doc := etree.NewDocument()
	if err := doc.ReadFromString(strings.TrimSuffix(fixtureResponse, "</samlp:Response>") + fixtureAssertion + "</samlp:Response>"); err != nil {
		t.Fatal(err)
	}
	root := doc.Root()
	assertion := root.ChildElements()[len(root.ChildElements())-1]
	ctx := dsig.NewDefaultSigningContext(dsig.TLSCertKeyStore(tls.Certificate{PrivateKey: key, Certificate: [][]byte{der}}))
	if err := ctx.SetSignatureMethod(dsig.RSASHA256SignatureMethod); err != nil {
		t.Fatal(err)
	}
	// Exclusive canonicalization: the signed copy and the element inside the
	// response then canonicalize the same, whatever the response declares.
	ctx.Canonicalizer = dsig.MakeC14N10ExclusiveCanonicalizerWithPrefixList("")
	signed, err := ctx.SignEnveloped(assertion)
	if err != nil {
		t.Fatal(err)
	}
	root.RemoveChild(assertion)
	root.AddChild(signed)
	s, err := doc.WriteToString()
	if err != nil {
		t.Fatal(err)
	}
	return s
}

func postForm(xmlDoc string) string {
	return url.Values{"SAMLResponse": {base64.StdEncoding.EncodeToString([]byte(xmlDoc))}, "RelayState": {"relay-1"}}.Encode()
}

func TestWriteSAMLFixtures(t *testing.T) {
	if os.Getenv("SAML_WRITE_FIXTURES") == "" {
		t.Skip("set SAML_WRITE_FIXTURES=1 to regenerate testdata/saml")
	}
	dir := "testdata/saml/"
	idpKey, idpDER := fixtureKey(t, "Requara test identity provider")
	otherKey, otherDER := fixtureKey(t, "Requara test other signer")

	write := func(name string, data []byte) {
		if err := os.WriteFile(dir+name, data, 0o644); err != nil {
			t.Fatal(err)
		}
	}
	write("idp-key.pem", pem.EncodeToMemory(&pem.Block{Type: "RSA PRIVATE KEY", Bytes: x509.MarshalPKCS1PrivateKey(idpKey)}))
	write("idp-cert.pem", pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: idpDER}))
	write("other-key.pem", pem.EncodeToMemory(&pem.Block{Type: "RSA PRIVATE KEY", Bytes: x509.MarshalPKCS1PrivateKey(otherKey)}))
	write("other-cert.pem", pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: otherDER}))

	md := saml.EntityDescriptor{
		EntityID: fixtureIdP,
		IDPSSODescriptors: []saml.IDPSSODescriptor{{
			SSODescriptor: saml.SSODescriptor{RoleDescriptor: saml.RoleDescriptor{
				ProtocolSupportEnumeration: "urn:oasis:names:tc:SAML:2.0:protocol",
				KeyDescriptors: []saml.KeyDescriptor{{
					Use:     "signing",
					KeyInfo: saml.KeyInfo{X509Data: saml.X509Data{X509Certificates: []saml.X509Certificate{{Data: base64.StdEncoding.EncodeToString(idpDER)}}}},
				}},
			}},
			SingleSignOnServices: []saml.Endpoint{{Binding: saml.HTTPRedirectBinding, Location: fixtureSSO}},
		}},
	}
	mdXML, err := xml.MarshalIndent(md, "", "  ")
	if err != nil {
		t.Fatal(err)
	}
	write("idp-metadata.xml", append([]byte(xml.Header), mdXML...))

	write("response-signed.form", []byte(postForm(signedResponse(t, idpKey, idpDER))))
	write("response-other-signer.form", []byte(postForm(signedResponse(t, otherKey, otherDER))))
	tampered := signedResponse(t, idpKey, idpDER)
	const from = "<saml:AttributeValue>Ana Lima</saml:AttributeValue>"
	if !strings.Contains(tampered, from) {
		t.Fatal("fixture text not found to tamper with")
	}
	write("response-tampered.form", []byte(postForm(strings.Replace(tampered, from, "<saml:AttributeValue>Eve Mallory</saml:AttributeValue>", 1))))
}
