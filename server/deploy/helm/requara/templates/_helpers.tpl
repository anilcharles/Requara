{{- define "requara.fullname" -}}
{{- if contains .Chart.Name .Release.Name -}}
{{- .Release.Name | trunc 63 | trimSuffix "-" -}}
{{- else -}}
{{- printf "%s-%s" .Release.Name .Chart.Name | trunc 63 | trimSuffix "-" -}}
{{- end -}}
{{- end -}}

{{- define "requara.labels" -}}
app.kubernetes.io/name: requara
app.kubernetes.io/instance: {{ .Release.Name }}
app.kubernetes.io/version: {{ .Chart.AppVersion | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version }}
{{- end -}}

{{- define "requara.selector" -}}
app.kubernetes.io/name: requara
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end -}}

{{/* Generated credentials for the bundled services: created once, then kept
     across upgrades (looked up from the existing Secret). */}}
{{- define "requara.generated" -}}
{{- $name := printf "%s-generated" (include "requara.fullname" .) -}}
{{- $old := (lookup "v1" "Secret" .Release.Namespace $name).data | default dict -}}
{{- $keys := list "postgres-password" "s3-secret-key" "bao-role-id" "bao-secret-id" -}}
{{- $out := dict -}}
{{- range $keys -}}
{{- if hasKey $old . -}}
{{- $_ := set $out . (index $old . | b64dec) -}}
{{- else if hasPrefix "bao-" . -}}
{{- $_ := set $out . uuidv4 -}}
{{- else -}}
{{- $_ := set $out . (randAlphaNum 32) -}}
{{- end -}}
{{- end -}}
{{- toYaml $out -}}
{{- end -}}

{{/* The server program: image.server, go (default) or rust. */}}
{{- define "requara.server" -}}
{{- $s := .Values.image.server | default "go" -}}
{{- if not (has $s (list "go" "rust")) -}}
{{- fail (printf "image.server must be go or rust, not %q" $s) -}}
{{- end -}}
{{- $s -}}
{{- end -}}

{{/* The image tag. Go defaults to the chart's appVersion (the release); the
     Rust image isn't published yet, so rust needs image.tag set. */}}
{{- define "requara.imageTag" -}}
{{- if eq (include "requara.server" .) "rust" -}}
{{- if or (not .Values.image.tag) (eq .Values.image.repository "ghcr.io/anilcharles/requara") -}}
{{- fail "image.server=rust needs image.repository (not the Go default) and image.tag of a Rust image (see server/deploy/README.md, \"Trying the Rust server\")" -}}
{{- end -}}
{{- .Values.image.tag -}}
{{- else -}}
{{- .Values.image.tag | default .Chart.AppVersion -}}
{{- end -}}
{{- end -}}
