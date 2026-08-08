# Loads .env then runs refine_check. Prints timing and result only.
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
cargo run -p capture-core --example refine_check
