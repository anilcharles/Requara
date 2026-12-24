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

{{/* The server program: image.server, rust (default) or go. */}}
{{- define "requara.server" -}}
{{- $s := .Values.image.server | default "rust" -}}
{{- if not (has $s (list "go" "rust")) -}}
{{- fail (printf "image.server must be rust or go, not %q" $s) -}}
{{- end -}}
{{- $s -}}
{{- end -}}

{{/* The image tag: image.tag, or the chart's appVersion (the release), with
     "-go" for the Go server. With the published image, go and a tag that is the
     Rust server's (1.0.0 and later, without -go) contradict each other. */}}
{{- define "requara.imageTag" -}}
{{- $tag := .Values.image.tag | default "" | toString -}}
{{- if ne (include "requara.server" .) "go" -}}
{{- $tag | default .Chart.AppVersion -}}
{{- else if not $tag -}}
{{- printf "%s-go" .Chart.AppVersion -}}
{{- else -}}
{{- if and (eq .Values.image.repository "ghcr.io/anilcharles/requara") (not (hasSuffix "-go" $tag)) (not (hasPrefix "0." $tag)) -}}
{{- fail (printf "image.server=go, but image.tag %q is the Rust server: leave image.tag empty or set it to %s-go" $tag $tag) -}}
{{- end -}}
{{- $tag -}}
{{- end -}}
{{- end -}}
