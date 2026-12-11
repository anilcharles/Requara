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

	"github.com/anilcharles/requara/server/api/internal/auth"
	"github.com/anilcharles/requara/server/api/internal/config"
)

// samlProviderIn is one SAML sign-in provider, as the Rust server sends it.
// The names are the Go config fields in camelCase. Certificates and keys are
// PEM or paths, as in the Go config. An empty attribute list gets the same
// defaults the Go server uses.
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

func (p samlProviderIn) config() config.AuthProvider {
	cfg := config.AuthProvider{
		ID: p.ID, Type: "saml", Name: p.Name, TrustEmail: p.TrustEmail,
		SAMLMetadataURL: p.MetadataURL, SAMLMetadataFile: p.MetadataFile, SAMLSSOURL: p.SSOURL,
		SAMLIdPEntityID: p.IdPEntityID, SAMLIdPCert: p.IdPCert, SAMLEntityID: p.EntityID,
		SAMLSPCertFile: p.SPCertFile, SAMLSPKeyFile: p.SPKeyFile,
		SAMLEmailAttrs: p.EmailAttrs, SAMLNameAttrs: p.NameAttrs, SAMLGroupsAttrs: p.GroupsAttrs,
	}
	return cfg
}

func (p samlProviderIn) options() auth.SAMLOptions {
	return auth.SAMLOptions{Frontend: p.Frontend, IdPMetadata: []byte(p.IdPMetadataXML)}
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

// nonNil keeps the JSON lists as [] rather than null: the Rust caller reads
// them as lists.
func nonNil(s []string) []string {
	if s == nil {
		return []string{}
	}
	return s
}

// finishOptions lets the tests fix the clock for the signed-response fixtures.
// Nothing in the input can set the time: production leaves this function alone.
var finishOptions = func(*auth.SAMLOptions) {}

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

// samlClaimsOut mirrors auth.Claims with camelCase names.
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
		o := req.Provider.options()
		u, id, err := auth.SAMLAuthURL(ctx, req.Provider.config(), o, req.RelayState)
		if err != nil {
			return err
		}
		return writeJSON(stdout, samlAuthnOutput{URL: u, RequestID: id})
	case "saml-finish":
		var req samlFinishInput
		if err := json.Unmarshal(in, &req); err != nil {
			return fmt.Errorf("saml-finish input: %w", err)
		}
		o := req.Provider.options()
		finishOptions(&o)
		r, err := http.NewRequest(http.MethodPost, req.Provider.Frontend+"/auth/saml/"+req.Provider.ID+"/acs", strings.NewReader(req.Form))
		if err != nil {
			return err
		}
		r.Header.Set("Content-Type", "application/x-www-form-urlencoded")
		cl, err := auth.SAMLFinish(ctx, req.Provider.config(), o, req.RequestID, r)
		if err != nil {
			return samlRefusal(err)
		}
		return writeJSON(stdout, samlClaimsOut{
			Subject: cl.Subject, Email: cl.Email, Name: cl.Name, Username: cl.Username,
			GivenName: cl.GivenName, FamilyName: cl.FamilyName, Roles: nonNil(cl.Roles), Groups: nonNil(cl.Groups),
			EmailVerified: cl.EmailVerified,
		})
	case "saml-metadata":
		var req samlProviderIn
		if err := json.Unmarshal(in, &req); err != nil {
			return fmt.Errorf("saml-metadata input: %w", err)
		}
		o := req.options()
		md, err := auth.SAMLMetadata(ctx, req.config(), o)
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
		raw, err := auth.SAMLFetchIdPMetadata(ctx, req.config())
		if err != nil {
			return err
		}
		_, err = stdout.Write(raw)
		return err
	}
	return errors.New("unknown saml command " + cmd)
}
