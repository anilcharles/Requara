package runner

import (
	"crypto/tls"
	"crypto/x509"
	"encoding/pem"
	"fmt"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

// oneLine is a PEM as a single-line field saves it: each line break becomes sep.
func oneLine(pemText, sep string) string {
	return strings.ReplaceAll(strings.TrimSpace(pemText), "\n", sep)
}

func TestRepairPEM(t *testing.T) {
	certPEM, keyPEM, _ := selfSigned(t, "a")
	other, _, _ := selfSigned(t, "b")
	chain := certPEM + other
	notASCII := "-----BEGIN PRIVATE KEY----- " + strings.Repeat("•", 40) + " -----END PRIVATE KEY-----"
	for _, normal := range []string{certPEM, keyPEM, chain, "not a pem", "-----BEGIN X----- no end", "", notASCII} {
		if got := repairPEM(normal); got != normal {
			t.Errorf("a normal value changed:\n%q\n->\n%q", normal, got)
		}
	}
	for _, sep := range []string{" ", ""} {
		for _, want := range []string{certPEM, keyPEM, chain} {
			if got := repairPEM(oneLine(want, sep)); got != want {
				t.Errorf("sep %q:\n%q\nwant\n%q", sep, got, want)
			}
		}
	}
	// A key with a line break somewhere inside is left alone; only all-on-one-line is repaired.
	mixed := "-----BEGIN A-----\nAAAA BBBB\n-----END A-----"
	if got := repairPEM(mixed); got != mixed {
		t.Errorf("got %q", got)
	}
}

// Issue #982: a key, chain and CA certificate kept in variables saved without
// their line breaks send like the normal ones.
func TestClientCertificateFromOneLineVariables(t *testing.T) {
	clientPEM, clientKey, clientCert := selfSigned(t, "requara-client")
	pool := x509.NewCertPool()
	pool.AddCert(clientCert.Leaf)
	srv := httptest.NewUnstartedServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		fmt.Fprint(w, "hello ", r.TLS.PeerCertificates[0].Subject.CommonName)
	}))
	srv.TLS = &tls.Config{ClientAuth: tls.RequireAndVerifyClientCert, ClientCAs: pool}
	srv.StartTLS()
	defer srv.Close()
	serverCA := string(pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: srv.Certificate().Raw}))
	unrelated, _, _ := selfSigned(t, "unrelated")
	settings := Settings{ClientCert: "{{cert}}", ClientKey: "{{key}}", CACert: "{{ca}}"}
	for _, sep := range []string{" ", ""} {
		vars := map[string]string{
			"cert": oneLine(clientPEM+unrelated, sep), // a chain
			"key":  oneLine(clientKey, sep),
			"ca":   oneLine(unrelated+serverCA, sep),
		}
		res := send(t, Spec{Method: "GET", URL: srv.URL, Settings: settings}, vars)
		if res.Error != "" || res.Body != "hello requara-client" {
			t.Errorf("sep %q: body %q err %q", sep, res.Body, res.Error)
		}
	}
	// What isn't a PEM gives the same errors as before.
	res := send(t, Spec{Method: "GET", URL: srv.URL, Settings: settings}, map[string]string{"cert": clientPEM, "key": "not a key", "ca": serverCA})
	if res.Error != "Client certificate: failed to find any PEM data in key input. Paste the PEM certificate and its unencrypted PEM key" {
		t.Errorf("got %q", res.Error)
	}
	res = send(t, Spec{Method: "GET", URL: srv.URL, Settings: Settings{CACert: "not a certificate"}}, nil)
	if res.Error != "CA certificate: no PEM certificate found in it" {
		t.Errorf("got %q", res.Error)
	}
}
