{{- define "trovr.fullname" -}}
{{- if contains .Chart.Name .Release.Name -}}
{{- .Release.Name | trunc 63 | trimSuffix "-" -}}
{{- else -}}
{{- printf "%s-%s" .Release.Name .Chart.Name | trunc 63 | trimSuffix "-" -}}
{{- end -}}
{{- end -}}

{{- define "trovr.labels" -}}
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version }}
app.kubernetes.io/name: {{ .Chart.Name }}
app.kubernetes.io/instance: {{ .Release.Name }}
app.kubernetes.io/version: {{ .Chart.AppVersion | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
{{- end -}}

{{/* Selector labels for one component: api or web. */}}
{{- define "trovr.selectorLabels" -}}
app.kubernetes.io/name: {{ .root.Chart.Name }}
app.kubernetes.io/instance: {{ .root.Release.Name }}
app.kubernetes.io/component: {{ .component }}
{{- end -}}

{{- define "trovr.secretName" -}}
{{- .Values.secrets.existingSecret | default (printf "%s-secrets" (include "trovr.fullname" .)) -}}
{{- end -}}

{{- define "trovr.serviceAccountName" -}}
{{- if .Values.serviceAccount.create -}}
{{- .Values.serviceAccount.name | default (include "trovr.fullname" .) -}}
{{- else -}}
{{- .Values.serviceAccount.name | default "default" -}}
{{- end -}}
{{- end -}}

{{- define "trovr.image" -}}
{{- printf "%s:%s" .image.repository (.image.tag | default .root.Chart.AppVersion) -}}
{{- end -}}

{{/* Restricted pod security: non-root, read-only root filesystem, no capabilities. */}}
{{- define "trovr.containerSecurityContext" -}}
allowPrivilegeEscalation: false
readOnlyRootFilesystem: true
capabilities:
  drop: ["ALL"]
{{- end -}}

{{/* "scheme://host[:port]" of a URL. */}}
{{- define "trovr.origin" -}}
{{- $url := urlParse . -}}
{{- printf "%s://%s" $url.scheme $url.host -}}
{{- end -}}

{{/*
Origins the browser calls besides the web one, for the CSP connect-src of the web
pods: web.cspConnectSrc when set, else the object storage that presigned URLs point
to and the OIDC issuer, derived from api.config the same way the API does.
*/}}
{{- define "trovr.cspConnectSrc" -}}
{{- if .Values.web.cspConnectSrc -}}
{{- .Values.web.cspConnectSrc -}}
{{- else -}}
{{- $config := .Values.api.config -}}
{{- $origins := list -}}
{{- $s3 := $config.APP__S3_PUBLIC_ENDPOINT_URL | default $config.APP__S3_ENDPOINT_URL -}}
{{- if $s3 -}}
{{- $origins = append $origins (include "trovr.origin" $s3) -}}
{{- else -}}
{{- /* AWS S3: the regional endpoint, or the bucket's own host without path style. */ -}}
{{- $region := $config.APP__S3_REGION | default "us-east-1" -}}
{{- if eq (toString $config.APP__S3_FORCE_PATH_STYLE | lower) "false" -}}
{{- $origins = append $origins (printf "https://%s.s3.%s.amazonaws.com" (required "api.config.APP__S3_BUCKET is required" $config.APP__S3_BUCKET) $region) -}}
{{- else -}}
{{- $origins = append $origins (printf "https://s3.%s.amazonaws.com" $region) -}}
{{- end -}}
{{- end -}}
{{- if and $config.APP__OIDC_ISSUER_URL (ne ($config.APP__AUTH_MODE | default "internal") "internal") -}}
{{- $origins = append $origins (include "trovr.origin" $config.APP__OIDC_ISSUER_URL) -}}
{{- end -}}
{{- $origins | uniq | join " " -}}
{{- end -}}
{{- end -}}
