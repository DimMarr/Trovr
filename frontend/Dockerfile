# syntax=docker/dockerfile:1

FROM node:26-alpine AS build
WORKDIR /app
# Node 25+ no longer bundles corepack; it provides the pnpm version pinned by
# "packageManager" in package.json.
RUN npm install --global corepack@0.36.0 && corepack enable
COPY package.json pnpm-lock.yaml ./
RUN --mount=type=cache,id=pnpm,target=/root/.local/share/pnpm/store \
    pnpm install --frozen-lockfile
COPY . .
RUN pnpm build

# Serves the SPA and proxies /api to the API, so one origin works everywhere.
FROM nginxinc/nginx-unprivileged:1-alpine
COPY nginx/security-headers.conf /etc/nginx/snippets/security-headers.conf
COPY nginx/default.conf.template /etc/nginx/templates/default.conf.template
COPY --from=build /app/dist /usr/share/nginx/html
ENV TROVR_API_URL=http://trovr-api:8080
# Space-separated origins added to the CSP connect-src (object storage, OIDC issuer).
ENV TROVR_CSP_CONNECT_SRC=""
# Strict-Transport-Security value; empty sends no header.
ENV TROVR_HSTS=""
EXPOSE 8080
