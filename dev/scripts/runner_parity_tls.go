//go:build ignore

// The TLS half of the test server of dev/scripts/e2e_runner_parity.py: HTTPS servers with a
// good, an untrusted, an expired and a wrong-host certificate, and HTTP/2. It prints one line
// of JSON with their ports and the CA certificate, and stops when its input is closed.
package main

import (
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/tls"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/json"
	"encoding/pem"
	"fmt"
	"io"
	"log"
	"math/big"
	"net"
	"net/http"
	"os"
	"time"
)

type issued struct {
	cert *x509.Certificate
	der  []byte
	key  *ecdsa.PrivateKey
}

func must[T any](v T, err error) T {
	if err != nil {
		log.Fatal(err)
	}
	return v
}

// issue makes a certificate signed by ca, or by itself when ca is nil.
func issue(ca *issued, isCA bool, from, to time.Time, dns []string, ips ...string) *issued {
	key := must(ecdsa.GenerateKey(elliptic.P256(), rand.Reader))
	t := &x509.Certificate{
		SerialNumber: big.NewInt(time.Now().UnixNano()), Subject: pkix.Name{CommonName: "Requara runner parity"},
		NotBefore: from, NotAfter: to, DNSNames: dns, IsCA: isCA, BasicConstraintsValid: true,
		KeyUsage: x509.KeyUsageDigitalSignature, ExtKeyUsage: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth},
	}
	if isCA {
		t.KeyUsage |= x509.KeyUsageCertSign
		t.ExtKeyUsage = nil
	}
	for _, ip := range ips {
		t.IPAddresses = append(t.IPAddresses, net.ParseIP(ip))
	}
	parent, signer := t, key
	if ca != nil {
		parent, signer = ca.cert, ca.key
	}
	der := must(x509.CreateCertificate(rand.Reader, t, parent, &key.PublicKey, signer))
	return &issued{must(x509.ParseCertificate(der)), der, key}
}

// echo answers with what arrived; /trailer adds a trailer and /empty has no body.
func echo(w http.ResponseWriter, r *http.Request) {
	body := must(io.ReadAll(r.Body))
	w.Header().Set("Date", "Thu, 01 Jan 2026 00:00:00 GMT")
	w.Header().Set("Content-Type", "application/json")
	if r.URL.Path == "/empty" {
		w.WriteHeader(http.StatusNoContent)
		return
	}
	if r.URL.Path == "/trailer" {
		w.Header().Set("Trailer", "X-Checksum")
		defer w.Header().Set("X-Checksum", "abc")
	}
	h := r.Header.Clone()
	if h.Get("Accept") == "*/*" { // a known difference, #1055
		h.Del("Accept")
	}
	must(0, json.NewEncoder(w).Encode(map[string]any{"proto": r.Proto, "method": r.Method, "uri": r.RequestURI,
		"headers": h, "length": r.ContentLength, "body": string(body)}))
}

func serve(c *issued, h2 bool) int {
	l := must(net.Listen("tcp", "127.0.0.1:0"))
	s := &http.Server{Handler: http.HandlerFunc(echo), ErrorLog: log.New(io.Discard, "", 0)}
	if !h2 {
		s.TLSNextProto = map[string]func(*http.Server, *tls.Conn, http.Handler){}
	}
	s.TLSConfig = &tls.Config{Certificates: []tls.Certificate{{Certificate: [][]byte{c.der}, PrivateKey: c.key}}}
	go func() { log.Fatal(s.ServeTLS(l, "", "")) }()
	return l.Addr().(*net.TCPAddr).Port
}

func main() {
	now := time.Now()
	from, to := now.Add(-time.Hour), now.Add(24*time.Hour)
	names, ip := []string{"localhost"}, "127.0.0.1"
	ca := issue(nil, true, from, to, nil)
	good := issue(ca, false, from, to, names, ip)
	out := map[string]any{
		"ca":        string(pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: ca.der})),
		"h1":        serve(good, false),
		"h2":        serve(good, true),
		"untrusted": serve(issue(nil, false, from, to, names, ip), false),
		"openssl":   serve(issue(nil, true, from, to, names, ip), false),
		"expired":   serve(issue(ca, false, now.Add(-48*time.Hour), now.Add(-24*time.Hour), names, ip), false),
		"wronghost": serve(issue(ca, false, from, to, []string{"a.test", "b.test"}, "10.0.0.1"), false),
		"noip":      serve(issue(nil, false, from, to, names), false),
	}
	fmt.Println(string(must(json.Marshal(out))))
	_, _ = io.Copy(io.Discard, os.Stdin)
}
