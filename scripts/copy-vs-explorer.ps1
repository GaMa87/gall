# Times Gall's copy against Explorer's copy engine on the same files (Windows).
#
#   powershell -ExecutionPolicy Bypass -File scripts\copy-vs-explorer.ps1 -Fixture C:\bench\fixture -Dest D:\bench
#
# Put -Dest on another drive than -Fixture to time a copy that moves the bytes.
# The fixture is made by the copy_bench example on its first run and kept.
# Explorer is driven through Shell.Application CopyHere (the engine behind Explorer's
# copy, with its dialogs turned off); its end is found by counting the copied files.
param(
    [Parameter(Mandatory)] [string] $Fixture,
    [Parameter(Mandatory)] [string] $Dest,
    [ValidateSet('small', 'medium', 'large')] [string] $Set = 'small',
    [int] $Rounds = 3
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot

Push-Location $repo
try {
    cargo build --release -p gall-core --example copy_bench
    if ($LASTEXITCODE) { throw 'build failed' }
} finally { Pop-Location }
$bench = Join-Path $repo 'target\release\examples\copy_bench.exe'

# Gall (also makes the fixture the first time).
$env:COPY_BENCH_ONLY = $Set
$out = & $bench $Fixture (Join-Path $Dest 'gall') $Rounds
Remove-Item Env:COPY_BENCH_ONLY
$out | Write-Host
if (-not (($out -join "`n") -match 'median\s+([\d.]+) ms')) { throw 'no median in copy_bench output' }
$gallMs = [double]$Matches[1]

# Explorer.
$src = Join-Path $Fixture $Set
$expected = @([IO.Directory]::EnumerateFiles($src, '*', 'AllDirectories')).Count
$shell = New-Object -ComObject Shell.Application
$times = @()
for ($i = 0; $i -lt $Rounds; $i++) {
    $target = Join-Path $Dest 'explorer'
    if (Test-Path $target) { Remove-Item -Recurse -Force $target }
    New-Item -ItemType Directory $target | Out-Null
    $copy = Join-Path $target $Set
    # 4 no progress dialog, 16 yes to all, 512 no folder prompt, 1024 no error dialog
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $shell.Namespace($target).CopyHere($src, 4 + 16 + 512 + 1024)
    while ($true) {
        if (Test-Path $copy) {
            $n = @([IO.Directory]::EnumerateFiles($copy, '*', 'AllDirectories')).Count
            if ($n -ge $expected) { break }
        }
        Start-Sleep -Milliseconds 500  # sparse: counting must not slow the copy
    }
    $sw.Stop()
    $times += $sw.Elapsed.TotalMilliseconds
    Remove-Item -Recurse -Force $target
}
$explorerMs = ($times | Sort-Object)[[int][math]::Floor($times.Count / 2)]

'{0,-9} {1,10:N0} ms' -f 'Gall', $gallMs
'{0,-9} {1,10:N0} ms' -f 'Explorer', $explorerMs
'Gall is {0:N1}x as fast as Explorer ({1} set, {2} files)' -f ($explorerMs / $gallMs), $Set, $expected
