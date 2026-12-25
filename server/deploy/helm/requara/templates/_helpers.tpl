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
{{- $keys := list "postgres-password" "s3-secret-key" "bao-role-id" "bao-secret-id" "session-hash-key" "encryption-key" -}}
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

{{/* The image tag: image.tag, or the chart's appVersion (the release). image.server chose the
     Go server up to chart 1.0.0; a kept "go" must not become the Rust server without a word. */}}
{{- define "requara.imageTag" -}}
{{- if eq (.Values.image.server | default "") "go" -}}
{{- fail "image.server=go: the Go server's last release is 1.0.0. Take image.server out of your values (with --reuse-values, use --reset-then-reuse-values instead), or stay on chart 1.0.0" -}}
{{- end -}}
{{- .Values.image.tag | default .Chart.AppVersion -}}
{{- end -}}

{{/* secrets.provider, "openbao" when unset (values kept from an older chart). */}}
{{- define "requara.provider" -}}
{{- $p := (.Values.secrets | default dict).provider | default "openbao" -}}
{{- if not (has $p (list "openbao" "vault" "kubernetes" "aws" "azure" "google")) -}}
{{- fail (printf "secrets.provider %q: use openbao, vault, kubernetes, aws, azure or google" $p) -}}
{{- end -}}
{{- $p -}}
{{- end -}}
