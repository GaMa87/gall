# Build the independent GPL Quick Share service for Windows (gall-quickshare.exe).
# It is KuickShare's rqs_lib protocol library with Gall's portability patches and a small
# stdin/stdout front end; scripts/build-quickshare.sh builds the same sources for macOS.
# Needs the Rust toolchain and protoc on PATH (or PROTOC set).
# Usage: scripts/build-quickshare.ps1 [output-directory] [corresponding-source.tar.gz]
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$output = if ($args[0]) { $args[0] } else { Join-Path $root 'target\quickshare-windows' }
$revision = '7a0cfc4b206e242144a901b8d6f2c17177544b44' # KuickShare v2.0.0
$sha256 = '869e186c0017e80a036d19fe8987bc5ae1a33bdf3d1e77167207c56bfd766246'
New-Item -ItemType Directory -Force $output | Out-Null
$output = (Resolve-Path $output).Path
$work = Join-Path $output ('.build.' + [guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory $work | Out-Null
try {
    $archive = Join-Path $work 'upstream.tar.gz'
    Invoke-WebRequest "https://codeload.github.com/the-beper/KuickShare/tar.gz/$revision" -OutFile $archive
    if ((Get-FileHash $archive -Algorithm SHA256).Hash.ToLower() -ne $sha256) { throw 'KuickShare archive checksum mismatch' }
    $source = Join-Path $work 'source'
    # The default output lies inside Gall's checkout, where git apply would find Gall's repository
    # and skip every file with exit status 0; the ceiling stops the search at the build folder.
    $ceiling = $env:GIT_CEILING_DIRECTORIES
    $env:GIT_CEILING_DIRECTORIES = $work
    New-Item -ItemType Directory $source | Out-Null
    tar -xzf $archive -C $source --strip-components=1
    if ($LASTEXITCODE) { throw 'tar failed' }
    git -C $source apply --unsafe-paths --directory=. (Join-Path $root 'packaging\kuickshare\gall-windows.patch')
    if ($LASTEXITCODE) { throw 'applying the Windows patch failed' }
    git -C $source apply --unsafe-paths --directory=. (Join-Path $root 'packaging\kuickshare\gall-macos.patch')
    if ($LASTEXITCODE) { throw 'applying the macOS patch failed' }
    git -C $source apply --unsafe-paths --directory=. (Join-Path $root 'packaging\kuickshare\gall-hotspot-client.patch')
    if ($LASTEXITCODE) { throw 'applying the hotspot client patch failed' }
    git -C $source apply --unsafe-paths --directory=. (Join-Path $root 'packaging\kuickshare\gall-receive-screen.patch')
    if ($LASTEXITCODE) { throw 'applying the receive screen patch failed' }
    git -C $source apply --unsafe-paths --directory=. (Join-Path $root 'packaging\kuickshare\gall-macos-sync.patch')
    if ($LASTEXITCODE) { throw 'applying the macOS sync patch failed' }
    git -C $source apply --unsafe-paths --directory=. (Join-Path $root 'packaging\kuickshare\gall-performance.patch')
    if ($LASTEXITCODE) { throw 'applying the performance patch failed' }
    Copy-Item (Join-Path $root 'packaging\kuickshare\rqs_lib-windows\safety_windows.rs') (Join-Path $source 'third_party\rqs_lib\src\')
    $service = Join-Path $source 'gall-service'
    Copy-Item -Recurse (Join-Path $root 'packaging\kuickshare\service') $service
    Copy-Item (Join-Path $source 'Cargo.lock') $service
    $env:CARGO_PROFILE_RELEASE_STRIP = 'symbols'
    cargo build --manifest-path (Join-Path $service 'Cargo.toml') --target-dir (Join-Path $output 'target') --release
    if ($LASTEXITCODE) { throw 'cargo build failed' }
    $notices = @(
        'gall-quickshare, bundled by Gall as an independent program (GPL-3.0).',
        'It is built from KuickShare v2.0.0 (rqs_lib) with Gall''s portability patches.',
        'Corresponding source is published with Gall releases.',
        'https://github.com/GaMa87/gall/releases'
    )
    foreach ($name in Get-Content (Join-Path $source 'build\license-files.txt')) {
        if (-not $name -or $name.StartsWith('#')) { continue }
        $notices += "`n--- $name ---"
        $notices += Get-Content -Raw (Join-Path $source $name)
    }
    Set-Content -Path (Join-Path $output 'quickshare-licenses.txt') -Value $notices -Encoding utf8
    if ($args[1]) {
        Set-Content -Path (Join-Path $service 'REBUILD-GALL-COMPANION.md') -Encoding utf8 -Value @(
            'This is the corresponding source of Gall''s bundled Quick Share service for Windows and macOS.',
            'It is KuickShare 2.0.0 (rqs_lib) with Gall''s portability patches applied, plus gall-service/.',
            'Use the Rust toolchain and protoc, then: cargo build --release --manifest-path gall-service/Cargo.toml',
            'The service is distributed separately under its own GPL terms. See LICENSE and THIRD_PARTY.md.'
        )
        New-Item -ItemType Directory -Force (Split-Path -Parent $args[1]) | Out-Null
        tar -czf $args[1] -C $work source
        if ($LASTEXITCODE) { throw 'archiving the corresponding source failed' }
    }
    Copy-Item (Join-Path $output 'target\release\gall-quickshare.exe') (Join-Path $output 'gall-quickshare.exe') -Force
    Write-Host "Built $(Join-Path $output 'gall-quickshare.exe')"
} finally {
    $env:GIT_CEILING_DIRECTORIES = $ceiling
    Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}
