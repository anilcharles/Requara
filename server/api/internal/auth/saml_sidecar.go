package auth

import (
	"context"
	"errors"
	"net/http"

	"github.com/crewjam/saml"

	"github.com/anilcharles/requara/server/api/internal/config"
)

// The functions below let a separate process (the spec-tools sidecar, which the
// Rust server starts) run the SAML steps with the same code as the Go server.
// They keep no state: the caller stores the request ID between the two steps.

// SAMLAuthURL returns the identity provider's sign-in address for an
// AuthnRequest, and the request ID the response must answer.
func SAMLAuthURL(ctx context.Context, cfg config.AuthProvider, frontend, relayState string) (string, string, error) {
	st := &loginState{}
	u, err := newSAML(cfg, frontend).authURL(ctx, st, relayState)
	if err != nil {
		return "", "", err
	}
	return u, st.SAMLRequestID, nil
}

// SAMLFinish checks a posted response against the request ID from SAMLAuthURL
// and returns the signed-in person's claims. An empty request ID is refused:
// an unsolicited response has nothing to answer.
func SAMLFinish(ctx context.Context, cfg config.AuthProvider, frontend, requestID string, r *http.Request) (*Claims, error) {
	if requestID == "" {
		return nil, errors.New("start signing in from Requara: this response answers no sign-in")
	}
	return newSAML(cfg, frontend).parse(r.WithContext(ctx), &loginState{SAMLRequestID: requestID})
}

// SAMLMetadata is this service provider's metadata, for the identity provider.
func SAMLMetadata(ctx context.Context, cfg config.AuthProvider, frontend string) (*saml.EntityDescriptor, error) {
	return newSAML(cfg, frontend).metadata(ctx)
}
