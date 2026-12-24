package main

import (
	"context"
	"crypto"
	"crypto/tls"
	"crypto/x509"
	"encoding/base64"
	"encoding/pem"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"os"
	"strings"
	"time"

	"github.com/crewjam/saml"
	"github.com/crewjam/saml/samlsp"
	dsig "github.com/russellhaering/goxmldsig"
)

// samlProvider signs in with a SAML 2.0 identity provider (Okta, Entra ID,
// Google Workspace, ADFS, Keycloak, OneLogin, JumpCloud, …), SP-initiated.
// It keeps no state: the server stores the request ID between the two steps.
type samlProvider struct {
	samlProviderIn
	// now, if not zero, replaces the clock (for checking fixed responses).
	now time.Time
}

func (p *samlProvider) acsURL() string { return p.Frontend + "/auth/saml/" + p.ID + "/acs" }

// MetadataURL is this service provider's metadata, for the identity provider.
func (p *samlProvider) metadataURL() string {
	return p.Frontend + "/auth/saml/" + p.ID + "/metadata"
}

func (p *samlProvider) entityID() string {
	if p.EntityID != "" {
		return p.EntityID
	}
	return p.metadataURL()
}

// pemOrFile accepts PEM text or a path to a PEM file.
func pemOrFile(v string) ([]byte, error) {
	if strings.Contains(v, "-----BEGIN") {
		return []byte(v), nil
	}
	return os.ReadFile(v)
}

// idpCertBase64 turns a PEM (or bare base64) certificate into the base64 DER
// that SAML metadata carries.
func idpCertBase64(v string) (string, error) {
	raw, err := pemOrFile(v)
	if err != nil {
		if !strings.ContainsAny(v, "/\\") {
			raw = []byte(v) // bare base64, as some admin consoles show it
		} else {
			return "", err
		}
	}
	if block, _ := pem.Decode(raw); block != nil {
		raw = block.Bytes
	} else {
		der, err := base64.StdEncoding.DecodeString(strings.Join(strings.Fields(string(raw)), ""))
		if err != nil {
			return "", errors.New("the IdP certificate is neither PEM nor base64")
		}
		raw = der
	}
	if _, err := x509.ParseCertificate(raw); err != nil {
		return "", fmt.Errorf("the IdP certificate doesn't parse: %w", err)
	}
	return base64.StdEncoding.EncodeToString(raw), nil
}

// load builds the service provider from the settings and the identity provider's metadata.
func (p *samlProvider) load(ctx context.Context) (*saml.ServiceProvider, error) {
	if p.IdPMetadataXML != "" && p.MetadataURL == "" && p.MetadataFile == "" {
		return nil, errors.New("identity provider metadata passed in, but the provider has no metadata URL or file")
	}
	var idp *saml.EntityDescriptor
	var err error
	switch {
	case p.IdPMetadataXML != "":
		idp, err = samlsp.ParseMetadata([]byte(p.IdPMetadataXML))
	case p.MetadataURL != "":
		u, perr := url.Parse(p.MetadataURL)
		if perr != nil {
			return nil, fmt.Errorf("%s metadata URL: %w", p.Name, perr)
		}
		ctx, cancel := context.WithTimeout(ctx, 15*time.Second)
		defer cancel()
		idp, err = samlsp.FetchMetadata(ctx, http.DefaultClient, *u)
	case p.MetadataFile != "":
		var raw []byte
		if raw, err = os.ReadFile(p.MetadataFile); err == nil {
			idp, err = samlsp.ParseMetadata(raw)
		}
	default:
		var cert string
		if cert, err = idpCertBase64(p.IdPCert); err == nil {
			idp = &saml.EntityDescriptor{
				EntityID: p.IdPEntityID,
				IDPSSODescriptors: []saml.IDPSSODescriptor{{
					SSODescriptor: saml.SSODescriptor{RoleDescriptor: saml.RoleDescriptor{
						ProtocolSupportEnumeration: "urn:oasis:names:tc:SAML:2.0:protocol",
						KeyDescriptors: []saml.KeyDescriptor{{
							Use:     "signing",
							KeyInfo: saml.KeyInfo{X509Data: saml.X509Data{X509Certificates: []saml.X509Certificate{{Data: cert}}}},
						}},
					}},
					SingleSignOnServices: []saml.Endpoint{{Binding: saml.HTTPRedirectBinding, Location: p.SSOURL}},
				}},
			}
		}
	}
	if err != nil {
		return nil, fmt.Errorf("can't load %s SAML metadata: %w", p.Name, err)
	}
	acs, _ := url.Parse(p.acsURL())
	meta, _ := url.Parse(p.metadataURL())
	sp := &saml.ServiceProvider{
		EntityID:          p.entityID(),
		MetadataURL:       *meta,
		AcsURL:            *acs,
		IDPMetadata:       idp,
		AuthnNameIDFormat: saml.UnspecifiedNameIDFormat,
		// Only SP-initiated sign-ins: an unsolicited response has no
		// stored state to tie it to, so it is refused.
		AllowIDPInitiated:    false,
		RejectSHA1Signatures: true,
	}
	if !p.now.IsZero() {
		sp.Clock = dsig.NewFakeClockAt(p.now)
	}
	if p.SPCertFile != "" {
		pair, err := tls.LoadX509KeyPair(p.SPCertFile, p.SPKeyFile)
		if err != nil {
			return nil, fmt.Errorf("%s SAML signing key: %w", p.Name, err)
		}
		cert, err := x509.ParseCertificate(pair.Certificate[0])
		if err != nil {
			return nil, err
		}
		signer, ok := pair.PrivateKey.(crypto.Signer)
		if !ok {
			return nil, fmt.Errorf("%s SAML signing key can't sign", p.Name)
		}
		sp.Key, sp.Certificate = signer, cert
		sp.SignatureMethod = "http://www.w3.org/2001/04/xmldsig-more#rsa-sha256"
	}
	return sp, nil
}

// authURL returns the identity provider's sign-in address with an
// AuthnRequest, and the request ID the response must answer.
func (p *samlProvider) authURL(ctx context.Context, relayState string) (address, requestID string, err error) {
	sp, err := p.load(ctx)
	if err != nil {
		return "", "", err
	}
	loc := sp.GetSSOBindingLocation(saml.HTTPRedirectBinding)
	if loc == "" {
		return "", "", fmt.Errorf("%s has no HTTP-Redirect sign-in endpoint in its metadata", p.Name)
	}
	req, err := sp.MakeAuthenticationRequest(loc, saml.HTTPRedirectBinding, saml.HTTPPostBinding)
	if err != nil {
		return "", "", err
	}
	u, err := req.Redirect(relayState, sp)
	if err != nil {
		return "", "", err
	}
	return u.String(), req.ID, nil
}

// parse checks the posted response against the request ID from authURL and turns its assertion
// into claims. An empty request ID is refused: an unsolicited response has nothing to answer.
func (p *samlProvider) parse(r *http.Request, requestID string) (*samlClaimsOut, error) {
	if requestID == "" {
		return nil, errors.New("start signing in from Requara: this response answers no sign-in")
	}
	// ParseResponse reads the parsed form.
	if err := r.ParseForm(); err != nil {
		return nil, err
	}
	sp, err := p.load(r.Context())
	if err != nil {
		return nil, err
	}
	as, err := sp.ParseResponse(r, []string{requestID})
	if err != nil {
		var ire *saml.InvalidResponseError
		if errors.As(err, &ire) && ire.PrivateErr != nil {
			err = ire.PrivateErr
		}
		return nil, fmt.Errorf("%s sign-in response rejected: %w", p.Name, err)
	}
	return p.claims(as)
}

// attrs gathers attribute values by name or friendly name.
func attrs(as *saml.Assertion) map[string][]string {
	out := map[string][]string{}
	for _, stmt := range as.AttributeStatements {
		for _, a := range stmt.Attributes {
			var vals []string
			for _, v := range a.Values {
				if s := strings.TrimSpace(v.Value); s != "" {
					vals = append(vals, s)
				}
			}
			for _, k := range []string{a.Name, a.FriendlyName} {
				if k != "" {
					out[strings.ToLower(k)] = append(out[strings.ToLower(k)], vals...)
				}
			}
		}
	}
	return out
}

func (p *samlProvider) claims(as *saml.Assertion) (*samlClaimsOut, error) {
	if as.Subject == nil || as.Subject.NameID == nil || strings.TrimSpace(as.Subject.NameID.Value) == "" {
		return nil, fmt.Errorf("%s sent no NameID", p.Name)
	}
	nameID := strings.TrimSpace(as.Subject.NameID.Value)
	a := attrs(as)
	first := func(names []string) string {
		for _, n := range names {
			if v := a[strings.ToLower(n)]; len(v) > 0 {
				return v[0]
			}
		}
		return ""
	}
	cl := &samlClaimsOut{
		Roles:         []string{},
		Groups:        []string{},
		Subject:       nameID,
		Email:         first(p.EmailAttrs),
		Name:          first(p.NameAttrs),
		GivenName:     first([]string{"givenName", "firstName", "http://schemas.xmlsoap.org/ws/2005/05/identity/claims/givenname", "urn:oid:2.5.4.42"}),
		FamilyName:    first([]string{"sn", "surname", "lastName", "http://schemas.xmlsoap.org/ws/2005/05/identity/claims/surname", "urn:oid:2.5.4.4"}),
		EmailVerified: p.TrustEmail,
	}
	if cl.Email == "" && (as.Subject.NameID.Format == string(saml.EmailAddressNameIDFormat) || strings.Contains(nameID, "@")) {
		cl.Email = nameID
	}
	cl.Username = cl.Email
	seen := map[string]bool{}
	for _, n := range p.GroupsAttrs {
		for _, g := range a[strings.ToLower(n)] {
			if !seen[g] {
				seen[g] = true
				cl.Groups = append(cl.Groups, g)
			}
		}
	}
	return cl, nil
}

// metadata is this service provider's SAML metadata XML.
func (p *samlProvider) metadata(ctx context.Context) (*saml.EntityDescriptor, error) {
	sp, err := p.load(ctx)
	if err != nil {
		return nil, err
	}
	return sp.Metadata(), nil
}

// idpMetadata returns the identity provider's metadata XML, read from
// its metadata URL or file and checked to parse, so a caller can keep it.
// Providers configured by certificate and SSO URL have none: an error.
func (p *samlProvider) idpMetadata(ctx context.Context) ([]byte, error) {
	var raw []byte
	switch {
	case p.MetadataURL != "":
		u, err := url.Parse(p.MetadataURL)
		if err != nil {
			return nil, err
		}
		ctx, cancel := context.WithTimeout(ctx, 15*time.Second)
		defer cancel()
		req, err := http.NewRequestWithContext(ctx, http.MethodGet, u.String(), nil)
		if err != nil {
			return nil, err
		}
		resp, err := http.DefaultClient.Do(req)
		if err != nil {
			return nil, err
		}
		defer resp.Body.Close()
		if resp.StatusCode != http.StatusOK {
			return nil, errors.New("identity provider metadata: HTTP " + resp.Status)
		}
		if raw, err = io.ReadAll(io.LimitReader(resp.Body, 4<<20)); err != nil {
			return nil, err
		}
	case p.MetadataFile != "":
		var err error
		if raw, err = os.ReadFile(p.MetadataFile); err != nil {
			return nil, err
		}
	default:
		return nil, errors.New("no identity provider metadata URL or file")
	}
	if _, err := samlsp.ParseMetadata(raw); err != nil {
		return nil, err
	}
	return raw, nil
}
