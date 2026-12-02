{{- define "station.name" -}}
{{- default .Chart.Name .Values.nameOverride | trunc 63 | trimSuffix "-" -}}
{{- end -}}

{{- define "station.fullname" -}}
{{- if .Values.fullnameOverride -}}
{{- .Values.fullnameOverride | trunc 63 | trimSuffix "-" -}}
{{- else -}}
{{- $name := default .Chart.Name .Values.nameOverride -}}
{{- if contains $name .Release.Name -}}
{{- .Release.Name | trunc 63 | trimSuffix "-" -}}
{{- else -}}
{{- printf "%s-%s" .Release.Name $name -}}
{{- end -}}
{{- end -}}
{{- end -}}

{{- define "station.labels" -}}
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version | replace "+" "_" | trunc 63 | trimSuffix "-" }}
{{ include "station.selectorLabels" . }}
app.kubernetes.io/version: {{ .Chart.AppVersion | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
{{- with .Values.commonLabels }}
{{ toYaml . }}
{{- end }}
{{- end -}}

{{- define "station.selectorLabels" -}}
app.kubernetes.io/name: {{ include "station.name" . }}
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end -}}

{{- define "station.serviceAccountName" -}}
{{- if .Values.serviceAccount.create -}}
{{- default (include "station.fullname" .) .Values.serviceAccount.name -}}
{{- else -}}
{{- default "default" .Values.serviceAccount.name -}}
{{- end -}}
{{- end -}}

{{- define "station.image" -}}
{{- printf "%s:%s" .Values.image.repository (default .Chart.AppVersion .Values.image.tag) -}}
{{- end -}}

{{/*
The environment both the migration and the server need.

The connection string travels by environment rather than as an argument: a DSN carries a
password, and arguments show up in `kubectl describe pod` and in every process listing in
the container.
*/}}
{{- define "station.databaseEnv" -}}
- name: STATION_DATABASE_URL
  valueFrom:
    secretKeyRef:
      name: {{ required "postgres.existingSecret is required" .Values.postgres.existingSecret }}
      key: {{ .Values.postgres.existingSecretKey }}
{{- end -}}

{{/*
The environment the gateway key travels by. OPENCODE_API_KEY is what the rig
client reads; the secret name is this chart's business.
*/}}
{{- define "station.llmEnv" -}}
- name: OPENCODE_API_KEY
  valueFrom:
    secretKeyRef:
      name: {{ required "llm.existingSecret is required" .Values.llm.existingSecret }}
      key: {{ .Values.llm.apiKeyKey }}
{{- end -}}
