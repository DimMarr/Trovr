# Trovr web client

The browser UI for Trovr: file browser, direct-to-storage uploads and downloads, version history, sharing (people and public links), shared-with-me and trash views.

Built with Vite, React, TypeScript, Tailwind CSS and [shadcn/ui](https://ui.shadcn.com), TanStack Query and React Router.

## Development

Requirements: Node.js 22+ and pnpm 10+, plus a running Trovr API (by default on `http://localhost:8080`, see the backend).

```sh
pnpm install
pnpm dev        # http://localhost:5173, proxies /api to http://localhost:8080
```

| Script           | What it does                                                             |
| ---------------- | ------------------------------------------------------------------------ |
| `pnpm dev`       | Dev server with hot reload                                               |
| `pnpm build`     | Type-check and build to `dist/`                                          |
| `pnpm typecheck` | TypeScript only                                                          |
| `pnpm lint`      | oxlint                                                                   |
| `pnpm format`    | Prettier (Tailwind classes sorted)                                       |
| `pnpm test`      | Vitest + Testing Library; the API and object storage are mocked with MSW |

## How it talks to the backend

- **Same origin as the API.** The client calls relative `/api/v1/...` URLs, so the API needs no CORS. In development Vite proxies `/api`; in production serve `dist/` and route `/api` to the backend on the same host (e.g. two paths on one ingress). Every other path must fall back to `index.html` (client-side routes such as `/folders/:id`, `/s/:token` and `/auth/callback`).
- **Sign-in methods** come from `GET /api/v1/auth/config`: the login page shows the internal form, registration and/or "Sign in with SSO" accordingly.
- **File bytes never go through the API**: uploads `PUT` and downloads `GET` presigned URLs on the object storage directly.

## Object storage CORS

Because the browser talks to the bucket directly, the bucket must accept cross-origin requests from the web origin. Browsers preflight the upload `PUT` (it carries a signed `Content-Type`). With any S3-compatible backend that supports `PutBucketCors` (AWS S3, MinIO, Garage, …):

```json
{
  "CORSRules": [
    {
      "AllowedOrigins": ["https://drive.example.com"],
      "AllowedMethods": ["GET", "PUT"],
      "AllowedHeaders": ["content-type"],
      "MaxAgeSeconds": 3600
    }
  ]
}
```

```sh
aws s3api put-bucket-cors --bucket trovr --cors-configuration file://cors.json \
  --endpoint-url https://s3.example.com
```

For local development, allow `http://localhost:5173`.

## Security headers and the Content-Security-Policy

The nginx image (`Dockerfile`, `nginx/`) sends `X-Content-Type-Options`, `X-Frame-Options: DENY`, `Referrer-Policy` and this Content-Security-Policy on every page and asset:

```
default-src 'self'; script-src 'self'; connect-src 'self' ${TROVR_CSP_CONNECT_SRC};
img-src 'self' data:; style-src 'self' 'unsafe-inline'; font-src 'self';
object-src 'none'; frame-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'
```

- **Scripts** only come from the bundle: no inline script, no `eval`. Keep it that way (no inline `<script>` in `index.html`, no libraries that compile code at runtime).
- **Styles** need `'unsafe-inline'`: sonner and Radix (react-remove-scroll) inject `<style>` elements at runtime.
- **connect-src** must list every other origin the browser calls: the object storage (presigned uploads; downloads are plain navigations) and, with OIDC, the issuer (discovery, token and refresh requests). Without them uploads or SSO fail with a CSP error in the browser console.
- **No frames**: OIDC tokens are renewed with refresh tokens only, never with a hidden iframe.

| Variable                | Default                 | Description                                                                                                            |
| ----------------------- | ----------------------- | ---------------------------------------------------------------------------------------------------------------------- |
| `TROVR_API_URL`         | `http://trovr-api:8080` | Where nginx proxies `/api`                                                                                             |
| `TROVR_CSP_CONNECT_SRC` | empty                   | Space-separated origins added to `connect-src`, e.g. `https://s3.example.com https://idp.example.com`                  |
| `TROVR_HSTS`            | empty (no header)       | `Strict-Transport-Security` value, e.g. `max-age=31536000; includeSubDomains`; only when the site is served over HTTPS |

## Access logs and public link tokens

A public link's token is its secret, and it sits in URL paths: `/s/<token>` (the page) and `/api/v1/public/<token>/...` (its API calls), plus the `Referer` of requests made from that page. The image's access log masks them (`/s/<redacted>`); nginx error lines about a failing upstream still contain the raw request line.

Any reverse proxy or ingress controller in front of Trovr logs the same paths: configure it to mask them too. With an nginx-based controller, reuse the `map` blocks from [`nginx/default.conf.template`](nginx/default.conf.template) (http level, e.g. ingress-nginx's `http-snippet`) and use the masked variables in its log format (`log-format-upstream`).

## OIDC (Keycloak or any OIDC provider)

When the server runs with `APP__AUTH_MODE=oidc` or `both`, the client signs in with the Authorization Code flow and PKCE, using the issuer and client id the server exposes. Configure the client in your identity provider as:

- **Public client** (no secret), standard flow enabled, PKCE method `S256`.
- **Redirect URI**: `https://<web origin>/auth/callback`; **post-logout redirect URI**: `https://<web origin>/login`; **web origin**: `https://<web origin>`.
- **Audience**: the API only accepts access tokens whose `aud` contains `APP__OIDC_CLIENT_ID`. In Keycloak, add an _Audience_ mapper to the client (or a dedicated client scope) that includes the client itself in the access token audience.
- Scopes: `openid profile email`. Tokens are renewed silently when the provider issues refresh tokens.

## Sessions

Internal sign-ins get a one-hour access token. It is kept in memory and mirrored to `sessionStorage`, so it survives a reload but not closing the tab; when it expires (or the API answers 401) the user is sent back to sign in and returns to the page they were on.
