{{- define "bento.name" -}}
{{- .Release.Name | trunc 63 | trimSuffix "-" -}}
{{- end -}}

{{- define "bento.labels" -}}
app.kubernetes.io/name: bento
app.kubernetes.io/instance: {{ .Release.Name }}
app.kubernetes.io/version: {{ .Chart.AppVersion | quote }}
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version | replace "+" "_" }}
{{- end -}}

{{- define "bento.selector" -}}
app.kubernetes.io/name: bento
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end -}}

{{/* The Secret that holds the database URL and the metrics token: the user's, or the chart's. */}}
{{- define "bento.databaseSecret" -}}
{{- .Values.database.existingSecret | default (include "bento.name" .) -}}
{{- end -}}

{{- define "bento.metricsSecret" -}}
{{- .Values.metrics.existingSecret | default (include "bento.name" .) -}}
{{- end -}}

{{- define "bento.metricsOn" -}}
{{- if or .Values.metrics.token .Values.metrics.existingSecret }}true{{ end -}}
{{- end -}}
