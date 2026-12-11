package auth

import (
	"context"
	"errors"
	"io"
	"net/http"
	"net/url"
	"os"
	"time"

	"github.com/crewjam/saml"
	"github.com/crewjam/saml/samlsp"
	dsig "github.com/russellhaering/goxmldsig"

	"github.com/anilcharles/requara/server/api/internal/config"
)

// The functions below let a separate process (the spec-tools sidecar, which the
// Rust server starts) run the SAML steps with the same code as the Go server.
// They keep no state: the caller stores the request ID between the two steps.

// SAMLOptions is what a caller adds to the provider settings.
type SAMLOptions struct {
	// Frontend is the public URL of Requara (no trailing slash).
	Frontend string
	// IdPMetadata is the identity provider's metadata XML, if the caller has
	// it. When set, the metadata URL or file is not read.
	IdPMetadata []byte
	// Now, if not zero, replaces the clock (for checking fixed responses).
	Now time.Time
}

// samlFor builds the provider. Metadata the caller passes in replaces the fetch
// from the configured metadata URL or file, and is refused for a provider set up
// by certificate (which has no metadata). The caller gets it from
// saml-idp-metadata, which reads the configured URL or file, so it is the same
// metadata; this function does not check it against the URL or file itself.
func samlFor(cfg config.AuthProvider, o SAMLOptions) (*samlProvider, error) {
	if len(o.IdPMetadata) > 0 && cfg.SAMLMetadataURL == "" && cfg.SAMLMetadataFile == "" {
		return nil, errors.New("identity provider metadata passed in, but the provider has no metadata URL or file")
	}
	p := newSAML(cfg, o.Frontend)
	p.idpXML = o.IdPMetadata
	if !o.Now.IsZero() {
		p.clock = dsig.NewFakeClockAt(o.Now)
	}
	return p, nil
}

// SAMLAuthURL returns the identity provider's sign-in address for an
// AuthnRequest, and the request ID the response must answer.
func SAMLAuthURL(ctx context.Context, cfg config.AuthProvider, o SAMLOptions, relayState string) (string, string, error) {
	p, err := samlFor(cfg, o)
	if err != nil {
		return "", "", err
	}
	st := &loginState{}
	u, err := p.authURL(ctx, st, relayState)
	if err != nil {
		return "", "", err
	}
	return u, st.SAMLRequestID, nil
}

// SAMLFinish checks a posted response against the request ID from SAMLAuthURL
// and returns the signed-in person's claims. An empty request ID is refused:
// an unsolicited response has nothing to answer.
func SAMLFinish(ctx context.Context, cfg config.AuthProvider, o SAMLOptions, requestID string, r *http.Request) (*Claims, error) {
	if requestID == "" {
		return nil, errors.New("start signing in from Requara: this response answers no sign-in")
	}
	// The response is read from the parsed form (as FinishSAML does).
	if err := r.ParseForm(); err != nil {
		return nil, err
	}
	p, err := samlFor(cfg, o)
	if err != nil {
		return nil, err
	}
	return p.parse(r.WithContext(ctx), &loginState{SAMLRequestID: requestID})
}

// SAMLMetadata is this service provider's metadata, for the identity provider.
func SAMLMetadata(ctx context.Context, cfg config.AuthProvider, o SAMLOptions) (*saml.EntityDescriptor, error) {
	p, err := samlFor(cfg, o)
	if err != nil {
		return nil, err
	}
	return p.metadata(ctx)
}

// SAMLFetchIdPMetadata returns the identity provider's metadata XML, read from
// its metadata URL or file and checked to parse, so a caller can keep it.
// Providers configured by certificate and SSO URL have none: an error.
func SAMLFetchIdPMetadata(ctx context.Context, cfg config.AuthProvider) ([]byte, error) {
	var raw []byte
	switch {
	case cfg.SAMLMetadataURL != "":
		u, err := url.Parse(cfg.SAMLMetadataURL)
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
	case cfg.SAMLMetadataFile != "":
		var err error
		if raw, err = os.ReadFile(cfg.SAMLMetadataFile); err != nil {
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
