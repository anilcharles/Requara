//go:build samlfixedclock

package main

import (
	"os"
	"time"

	"github.com/anilcharles/requara/server/api/internal/auth"
)

// The end-to-end test builds this file in (go build -tags samlfixedclock) so the
// fixed responses in testdata/saml are valid at the clock it sets from
// SAML_FIXED_NOW. Production builds do not include it: nothing in the input or
// the environment sets the clock.
func init() {
	at, err := time.Parse(time.RFC3339, os.Getenv("SAML_FIXED_NOW"))
	if err != nil {
		return
	}
	finishOptions = func(o *auth.SAMLOptions) { o.Now = at }
}
