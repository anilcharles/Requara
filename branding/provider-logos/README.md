# Sign-in provider logos

Shared by the web app (`server/web`) and the desktop app (`desktop/`). Keep one copy here; do not duplicate these files in either app.

| File | Provider | Source | Licence / terms |
| --- | --- | --- | --- |
| `google.svg` | Google | The "G" from Google's Sign-in branding kit (`signin-assets.zip`, linked from developers.google.com/identity/branding-guidelines). Taken from the kit's button sample and cropped to the G; the button background and outline are removed. | Google's branding guidelines: use the standard colour G on white, do not change its colour or size ratio. |
| `microsoft.svg` | Microsoft, and ADFS (Microsoft) | Official "MS-SymbolLockup" logo from learn.microsoft.com (Sign in with Microsoft branding guidelines). | Microsoft's branding guidelines: do not alter the logo. |
| `github.svg` | GitHub | Octocat mark, Simple Icons (`simple-icons` 16.40.0, `github`). Monochrome, `fill="currentColor"`: draw it in the theme's text colour (dark on light, white on dark). | Simple Icons: CC0 1.0. The mark is GitHub's trademark; use it only to name the provider. |
| `gitlab.svg` | GitLab | Simple Icons (`gitlab`), fill `#FC6D26`. | Simple Icons: CC0 1.0. Trademark of GitLab Inc. |
| `okta.svg` | Okta | Simple Icons (`okta`), fill `#007DC1`. | Simple Icons: CC0 1.0. Trademark of Okta, Inc. |
| `auth0.svg` | Auth0 | Simple Icons (`auth0`), fill `#EB5424`. | Simple Icons: CC0 1.0. Trademark of Okta, Inc. |
| `keycloak.svg` | Keycloak | Simple Icons (`keycloak`). Monochrome, `fill="currentColor"`, because its brand grey is unreadable on the dark theme. | Simple Icons: CC0 1.0. Trademark of the Keycloak project. |
| `authentik.svg` | authentik | Simple Icons (`authentik`), fill `#FD4B2D`. | Simple Icons: CC0 1.0. |
| `fusionauth.svg` | FusionAuth | Simple Icons (`fusionauth`), fill `#F58320`. | Simple Icons: CC0 1.0. |

Simple Icons is at https://github.com/simple-icons/simple-icons (CC0 1.0, see its `LICENSE.md`). Simple Icons' `title` element is removed from each file; the `<svg>` gets a `fill` attribute with the brand colour.

## Providers without a logo here

OneLogin, JumpCloud, Ping, AWS Cognito, ZITADEL, Dex and Casdoor have no logo in Simple Icons and no clearly licensed source yet. The sign-in buttons show a letter square for them until a source is added here.

## Rules

- SVGs are 18 px wide in the UI; the 22 px slot carries no background behind a logo.
- Add a row to the table above for each new file, with its source and licence.
