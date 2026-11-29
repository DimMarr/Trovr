# Changelog

All notable changes to Trovr are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/) (before 1.0, minor versions may break the API or the configuration).

## [Unreleased]

## [0.1.0] - 2026-11-29

First public release.

### Added

- Folders and files on PostgreSQL metadata and any S3-compatible object storage, with direct-to-storage uploads and downloads through presigned URLs.
- File version history and a restorable trash.
- Sharing with people (viewer or editor, inherited by whole folders) and read-only public links that can be revoked and can expire.
- Sign-in with built-in accounts (argon2, RS256 tokens), any OIDC provider (Authorization Code + PKCE), or both.
- React web client: browser, upload queue, versions, share dialog, shared-with-me and trash views, public link page.
- Distroless API image, nginx web image, docker-compose stack with Garage, and a Helm chart.
- Optional per-user storage quota (`APP__USER_QUOTA_BYTES`), with usage reported by `GET /api/v1/me`.
- Rate limiting of sign-in and registration per client IP (`APP__AUTH_RATE_LIMIT_*`, `APP__TRUSTED_PROXY_HOPS`).
- Content-Security-Policy and optional HSTS on the web client (`TROVR_CSP_CONNECT_SRC`, `TROVR_HSTS`).

### Security

- Nodes now belong to the owner of their folder tree, so a sharee whose access is revoked loses access to what they created inside the share ([#18](https://github.com/DimMarr/Trovr/issues/18)).
- Sharing by email only trusts addresses an identity provider verified, or that no verified account claims ([#19](https://github.com/DimMarr/Trovr/issues/19)).
- Sign-in has constant timing for unknown accounts and bounded Argon2 concurrency ([#20](https://github.com/DimMarr/Trovr/issues/20)).
- Internal tokens of deactivated accounts are refused immediately ([#21](https://github.com/DimMarr/Trovr/issues/21)).
- OIDC signing keys are cached, and tokens from other issuers never cause requests to the identity provider ([#22](https://github.com/DimMarr/Trovr/issues/22)).
- Uploads are recorded before they are presigned, their size is signed into the URL, unconfirmed uploads and failed purge deletions are swept from storage ([#23](https://github.com/DimMarr/Trovr/issues/23)).
- Public link tokens are masked in the web client's access logs ([#24](https://github.com/DimMarr/Trovr/issues/24)).

### Known limitations

- Internal account emails are not verified ([#49](https://github.com/DimMarr/Trovr/issues/49)); keep registration closed on public instances.
- Internal sessions cannot be revoked before their token expires ([#48](https://github.com/DimMarr/Trovr/issues/48)).

[Unreleased]: https://github.com/DimMarr/Trovr/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/DimMarr/Trovr/releases/tag/v0.1.0
