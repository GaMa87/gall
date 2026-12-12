$ErrorActionPreference = "Stop"
$root = Join-Path ([IO.Path]::GetTempPath()) ("gall-portable-test-" + [guid]::NewGuid().ToString("N"))
$savedAppData = $env:APPDATA
$savedLocalAppData = $env:LOCALAPPDATA
$savedPrograms = $env:GALL_TEST_PROGRAMS
try {
  $repo = Join-Path $root "repo"
  $scripts = Join-Path $repo "scripts"
  $release = Join-Path $repo "target\release"
  $env:APPDATA = Join-Path $root "appdata"
  $env:LOCALAPPDATA = Join-Path $root "local"
  $env:GALL_TEST_PROGRAMS = Join-Path $root "programs"
  $pinDir = Join-Path $env:APPDATA "Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"
  $installDir = Join-Path $env:LOCALAPPDATA "Programs\Gall"
  New-Item -ItemType Directory -Force $scripts, $release, $pinDir, $installDir, $env:GALL_TEST_PROGRAMS | Out-Null
  Set-Content (Join-Path $repo "Cargo.toml") 'version = "1.2.3"'
  Set-Content (Join-Path $repo "LICENSE") "license"
  Set-Content (Join-Path $repo "THIRD-PARTY-NOTICES.md") "notices"
  Set-Content (Join-Path $release "gall.exe") "new build"
  Set-Content (Join-Path $installDir "gall.exe") "old build"
  Set-Content (Join-Path $installDir "portable") ""
  New-Item -ItemType Directory (Join-Path $installDir "UserData") | Out-Null
  Set-Content (Join-Path $installDir "UserData\settings") "preserve"

  $shell = New-Object -ComObject WScript.Shell
  $pin = Join-Path $pinDir "Gall.lnk"
  $shortcut = $shell.CreateShortcut($pin)
  $shortcut.TargetPath = Join-Path $root "old\gall.exe"
  $shortcut.Save()

  $source = Get-Content -Raw (Join-Path $PSScriptRoot "portable.ps1")
  $programs = '[Environment]::GetFolderPath("Programs")'
  $refresh = '& "$env:SystemRoot\System32\ie4uinit.exe" -show'
  if (-not $source.Contains($programs) -or -not $source.Contains($refresh)) {
    throw "The test's shortcut isolation hooks need updating."
  }
  $source = $source.Replace($programs, '$env:GALL_TEST_PROGRAMS').Replace($refresh, '# Shell refresh is not needed in this isolated test.')
  $script = Join-Path $scripts "portable.ps1"
  Set-Content -LiteralPath $script -Value $source
  $hostExe = (Get-Process -Id $PID).Path

  & $hostExe -NoProfile -File $script -NoBuild
  if ($LASTEXITCODE -ne 0) { throw "Default installation failed." }
  if ((Get-Content -Raw (Join-Path $installDir "gall.exe")).Trim() -ne "new build") { throw "Installed executable was not updated." }
  if ((Get-Content -Raw (Join-Path $installDir "UserData\settings")).Trim() -ne "preserve" -or
      -not (Test-Path (Join-Path $installDir "portable"))) { throw "Portable data was not preserved." }
  foreach ($link in @($pin, (Join-Path $env:GALL_TEST_PROGRAMS "Gall.lnk"))) {
    if ($shell.CreateShortcut($link).TargetPath -ine (Join-Path $installDir "gall.exe")) { throw "Incorrect shortcut target: $link" }
  }

  Set-Content (Join-Path $release "gall.exe") "another build"
  & $hostExe -NoProfile -File $script -NoBuild -NoInstall
  if ($LASTEXITCODE -ne 0) { throw "Package-only build failed." }
  if ((Get-Content -Raw (Join-Path $installDir "gall.exe")).Trim() -ne "new build") { throw "-NoInstall changed the installed executable." }
  if (-not (Test-Path (Join-Path $repo "dist\Gall-1.2.3-windows-x64-portable.zip"))) { throw "Portable zip was not created." }

  $ErrorActionPreference = "Continue"
  & $hostExe -NoProfile -File $script -NoInstall -Install 2>&1 | Out-Null
  $ErrorActionPreference = "Stop"
  if ($LASTEXITCODE -eq 0) { throw "Conflicting install options were accepted." }
  "Portable installation tests passed."
} finally {
  $env:APPDATA = $savedAppData
  $env:LOCALAPPDATA = $savedLocalAppData
  $env:GALL_TEST_PROGRAMS = $savedPrograms
  if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force }
}
