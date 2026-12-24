package main

import (
	"context"
	"encoding/json"
	"encoding/xml"
	"errors"
	"fmt"
	"io"
	"net/http"
	"strings"
	"time"
)

// samlProviderIn is one SAML sign-in provider, as the Rust server sends it.
// Certificates and keys are PEM or paths; the attribute lists have their defaults filled in.
type samlProviderIn struct {
	ID           string   `json:"id"`
	Name         string   `json:"name"`
	TrustEmail   bool     `json:"trustEmail"`
	MetadataURL  string   `json:"metadataUrl"`
	MetadataFile string   `json:"metadataFile"`
	SSOURL       string   `json:"ssoUrl"`
	IdPEntityID  string   `json:"idpEntityId"`
	IdPCert      string   `json:"idpCert"`
	EntityID     string   `json:"entityId"`
	SPCertFile   string   `json:"spCertFile"`
	SPKeyFile    string   `json:"spKeyFile"`
	EmailAttrs   []string `json:"emailAttrs"`
	NameAttrs    []string `json:"nameAttrs"`
	GroupsAttrs  []string `json:"groupsAttrs"`
	// Frontend is Requara's public URL, with no trailing slash.
	Frontend string `json:"frontend"`
	// IdPMetadataXML is the identity provider's metadata, if the caller has
	// fetched it (see saml-idp-metadata). It is used instead of the URL or file.
	IdPMetadataXML string `json:"idpMetadataXml"`
}

// samlError is a refusal the caller can act on. Code is stable (the Rust server
// matches it, not the words); Message is the identity provider's reason.
type samlError struct {
	Code    string
	Message string
}

func (e *samlError) Error() string { return e.Message }

// samlRefusal names a refused response by code. The words are the library's;
// the code is what the caller relies on.
func samlRefusal(err error) error {
	code := ""
	if strings.Contains(err.Error(), "Could not verify certificate against trusted certs") {
		code = "untrusted_cert"
	}
	return &samlError{Code: code, Message: err.Error()}
}

// fixedNow lets the tests fix the clock for the signed-response fixtures.
// Nothing in the input can set the time: production leaves it zero.
var fixedNow time.Time

type samlAuthnInput struct {
	Provider   samlProviderIn `json:"provider"`
	RelayState string         `json:"relayState"`
}

type samlAuthnOutput struct {
	URL       string `json:"url"`
	RequestID string `json:"requestId"`
}

type samlFinishInput struct {
	Provider  samlProviderIn `json:"provider"`
	RequestID string         `json:"requestId"`
	// Form is the body the identity provider posted to the ACS URL, as sent
	// (application/x-www-form-urlencoded: SAMLResponse and RelayState).
	Form string `json:"form"`
}

// samlClaimsOut is who signed in. Its lists are never null: the Rust caller reads them as lists.
type samlClaimsOut struct {
	Subject       string   `json:"subject"`
	Email         string   `json:"email"`
	Name          string   `json:"name"`
	Username      string   `json:"username"`
	GivenName     string   `json:"givenName"`
	FamilyName    string   `json:"familyName"`
	Roles         []string `json:"roles"`
	Groups        []string `json:"groups"`
	EmailVerified bool     `json:"emailVerified"`
}

// runSAML handles the saml-* commands. Each reads one JSON object on stdin.
// saml-authn and saml-finish write JSON, saml-metadata writes the SP metadata
// XML, and saml-idp-metadata writes the identity provider's metadata XML.
func runSAML(cmd string, in []byte, stdout io.Writer) error {
	ctx := context.Background()
	switch cmd {
	case "saml-authn":
		var req samlAuthnInput
		if err := json.Unmarshal(in, &req); err != nil {
			return fmt.Errorf("saml-authn input: %w", err)
		}
		p := samlProvider{samlProviderIn: req.Provider}
		u, id, err := p.authURL(ctx, req.RelayState)
		if err != nil {
			return err
		}
		return writeJSON(stdout, samlAuthnOutput{URL: u, RequestID: id})
	case "saml-finish":
		var req samlFinishInput
		if err := json.Unmarshal(in, &req); err != nil {
			return fmt.Errorf("saml-finish input: %w", err)
		}
		p := samlProvider{samlProviderIn: req.Provider, now: fixedNow}
		r, err := http.NewRequest(http.MethodPost, req.Provider.Frontend+"/auth/saml/"+req.Provider.ID+"/acs", strings.NewReader(req.Form))
		if err != nil {
			return err
		}
		r.Header.Set("Content-Type", "application/x-www-form-urlencoded")
		cl, err := p.parse(r.WithContext(ctx), req.RequestID)
		if err != nil {
			return samlRefusal(err)
		}
		return writeJSON(stdout, cl)
	case "saml-metadata":
		var req samlProviderIn
		if err := json.Unmarshal(in, &req); err != nil {
			return fmt.Errorf("saml-metadata input: %w", err)
		}
		p := samlProvider{samlProviderIn: req}
		md, err := p.metadata(ctx)
		if err != nil {
			return err
		}
		out, err := xml.MarshalIndent(md, "", "  ")
		if err != nil {
			return err
		}
		_, err = stdout.Write(append([]byte(xml.Header), out...))
		return err
	case "saml-idp-metadata":
		var req samlProviderIn
		if err := json.Unmarshal(in, &req); err != nil {
			return fmt.Errorf("saml-idp-metadata input: %w", err)
		}
		p := samlProvider{samlProviderIn: req}
		raw, err := p.idpMetadata(ctx)
		if err != nil {
			return err
		}
		_, err = stdout.Write(raw)
		return err
	}
	return errors.New("unknown saml command " + cmd)
}
