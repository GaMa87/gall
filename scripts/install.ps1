# Installs or updates Gall on Windows 10/11 from GitHub Releases:
#   irm https://raw.githubusercontent.com/GaMa87/gall/main/scripts/install.ps1 | iex
# The installer is checked against the release's SHA256SUMS before it runs. It
# installs for the current user only, so no administrator prompt appears.
# Set $env:GALL_VERSION = "0.4.0" first to install a specific version.
& {
  $ErrorActionPreference = 'Stop'
  $ProgressPreference = 'SilentlyContinue'
  [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
  $repo = 'GaMa87/gall'

  $version = $env:GALL_VERSION
  if (-not $version) {
    $release = Invoke-RestMethod -UseBasicParsing -Headers @{ 'User-Agent' = 'gall-install' } `
      "https://api.github.com/repos/$repo/releases/latest"
    $version = $release.tag_name
  }
  $version = $version.TrimStart('v')
  if ($version -notmatch '^[0-9A-Za-z.\-]+$') { throw "Could not determine the latest Gall version." }

  $base = "https://github.com/$repo/releases/download/v$version"
  $setup = "Gall_${version}_x64-setup.exe"
  $tmp = Join-Path ([IO.Path]::GetTempPath()) ("gall-install-" + [Guid]::NewGuid())
  New-Item -ItemType Directory -Path $tmp | Out-Null
  try {
    Write-Host "Downloading Gall $version..."
    $exe = Join-Path $tmp $setup
    Invoke-WebRequest -UseBasicParsing "$base/$setup" -OutFile $exe
    $sums = (Invoke-WebRequest -UseBasicParsing "$base/SHA256SUMS").Content
    if ($sums -is [byte[]]) { $sums = [Text.Encoding]::UTF8.GetString($sums) }

    $expected = $null
    foreach ($line in $sums -split "`n") {
      $parts = $line.Trim() -split '\s+'
      if ($parts.Count -eq 2 -and $parts[1] -eq $setup) { $expected = $parts[0] }
    }
    if (-not $expected) { throw "$setup is not listed in SHA256SUMS." }
    $actual = (Get-FileHash -Algorithm SHA256 $exe).Hash
    if ($actual -ne $expected) { throw "Checksum mismatch for $setup; nothing was installed." }

    Write-Host "Installing..."
    $proc = Start-Process -FilePath $exe -ArgumentList '/S' -Wait -PassThru
    if ($proc.ExitCode -ne 0) { throw "The installer exited with code $($proc.ExitCode)." }
    Write-Host "Installed Gall $version. Open it from the Start menu."
  } finally {
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
  }
}
