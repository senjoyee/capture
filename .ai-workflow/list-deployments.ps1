# Lists Azure OpenAI deployments. Prints id, model, status only — never the key.
$ErrorActionPreference = 'Stop'
Get-Content .env | ForEach-Object {
  if ($_ -match '^\s*#' -or $_ -match '^\s*$') { return }
  $n, $v = $_.Split('=', 2)
  Set-Item "env:$($n.Trim())" ($v.Trim().Trim('"').Trim("'"))
}
if (-not $env:AZURE_API_KEY) {
  Write-Output 'KEY_MISSING'
  exit 1
}
$ep = 'https://ai-joyeesen-5297.cognitiveservices.azure.com'
$uri = "$ep/openai/deployments?api-version=2023-03-15-preview"
$r = Invoke-RestMethod -Uri $uri -Headers @{ 'api-key' = $env:AZURE_API_KEY }
$r.data | ForEach-Object {
  '{0}|{1}|{2}' -f $_.id, $_.model, $_.status
}
