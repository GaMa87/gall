# Builds the portable Windows release: a zip with gall.exe. Settings stay in the user
# profile so a new version finds them; an empty `portable` file next to the exe switches to .\UserData.
#   ./scripts/portable.ps1                 build, pack, and install
#   ./scripts/portable.ps1 -NoBuild        pack and install an existing target\release\gall.exe
#   ./scripts/portable.ps1 -NoQuickShare   build without the bundled Android Quick Share service
#   ./scripts/portable.ps1 -NoInstall      build and pack without updating the installed copy
#   ./scripts/portable.ps1 -InstallDir <dir>  install to a different directory
# Output: dist\Gall-<version>-windows-x64-portable.zip
# gall.exe embeds the Quick Share service (scripts/build-quickshare.ps1, needs protoc). It is
# built into target\quickshare-windows and rebuilt when its sources are newer; set
# GALL_QUICKSHARE_BIN to use another build.
# Installation closes Gall instances running from the install folder, keeps a `portable` marker and
# UserData there, writes a Start menu "Gall" shortcut with the app's AppUserModelID, and retargets
# taskbar pins of Gall to the installed exe. Windows has no API to add a new taskbar pin, so the
# first time pin the running Gall once (right-click > Pin to taskbar); the pin then follows updates.
param([switch]$NoBuild, [switch]$NoQuickShare, [switch]$Install, [switch]$NoInstall, [string]$InstallDir)
$ErrorActionPreference = "Stop"
if ($NoInstall -and ($Install -or $InstallDir)) {
  throw "-NoInstall cannot be combined with -Install or -InstallDir"
}
$repo = Split-Path $PSScriptRoot -Parent
Push-Location $repo
try {
  $version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
  if (-not $NoBuild -and -not $NoQuickShare -and -not $env:GALL_QUICKSHARE_BIN) {
    $serviceDir = Join-Path $repo "target\quickshare-windows"
    $service = Join-Path $serviceDir "gall-quickshare.exe"
    $built = if (Test-Path $service) { (Get-Item $service).LastWriteTimeUtc } else { [datetime]::MinValue }
    $inputs = @(Get-ChildItem -Recurse -File (Join-Path $repo "packaging\kuickshare")) + @(Get-Item (Join-Path $repo "scripts\build-quickshare.ps1"))
    if ($inputs | Where-Object { $_.LastWriteTimeUtc -gt $built } | Select-Object -First 1) {
      if (-not (Get-Command protoc -ErrorAction SilentlyContinue) -and -not $env:PROTOC) {
        throw "Quick Share needs protoc on PATH or PROTOC set (scoop install protobuf), or pass -NoQuickShare"
      }
      & (Join-Path $PSScriptRoot "build-quickshare.ps1") $serviceDir
      if (-not $?) { throw "building the Quick Share service failed" }
    }
    # Only for this build: a session variable would embed this copy in later builds too.
    $previousBin = $env:GALL_QUICKSHARE_BIN
    $env:GALL_QUICKSHARE_BIN = $service
    $restoreBin = $true
  }
  if (-not $NoBuild) {
    # Release exe only: the frontend is embedded in it, no installer needed.
    & .\node_modules\.bin\tauri.cmd build --no-bundle
    if ($LASTEXITCODE) { throw "tauri build failed ($LASTEXITCODE)" }
  }
  $exe = Join-Path $repo "target\release\gall.exe"
  if (-not (Test-Path $exe)) { throw "$exe not found; run without -NoBuild" }

  $name = "Gall-$version-windows-x64-portable"
  $stage = Join-Path $repo "dist\$name"
  if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
  New-Item -ItemType Directory -Force $stage | Out-Null
  Copy-Item $exe (Join-Path $stage "gall.exe")
  Copy-Item LICENSE, THIRD-PARTY-NOTICES.md $stage
  @"
Gall $version, portable

Run gall.exe. Nothing is installed. Settings and data are kept in your user
profile (%APPDATA%\gall and %LOCALAPPDATA%\gall), so a newer version you unzip
elsewhere finds them and you do not have to set everything up again.

To keep everything next to gall.exe instead (for example on a USB drive), create
an empty file named "portable" beside it; settings, data, logs and the browser
engine's cache then live in the UserData folder.

Requires the Microsoft Edge WebView2 Runtime, which Windows 10 and 11 include.
If gall.exe does not start, install it from
https://developer.microsoft.com/microsoft-edge/webview2/

https://github.com/GaMa87/gall
"@ -replace "`r?`n", "`r`n" | Set-Content -Encoding utf8 (Join-Path $stage "README.txt")

  $zip = Join-Path $repo "dist\$name.zip"
  if (Test-Path $zip) { Remove-Item $zip -Force }
  Compress-Archive -Path $stage -DestinationPath $zip
  $mb = [math]::Round((Get-Item $zip).Length / 1MB, 1)
  "Built $zip ($mb MB)"

  if (-not $NoInstall) {
    if (-not $InstallDir) { $InstallDir = Join-Path $env:LOCALAPPDATA "Programs\Gall" }
    New-Item -ItemType Directory -Force $InstallDir | Out-Null
    $InstallDir = (Resolve-Path $InstallDir).Path
    $target = Join-Path $InstallDir "gall.exe"

    # A running gall.exe is locked: close the instances started from there, window by window.
    $running = { @(Get-Process gall -ErrorAction SilentlyContinue | Where-Object { $_.Path -and $_.Path -ieq $target }) }
    $deadline = (Get-Date).AddSeconds(20)
    while (($procs = & $running).Count -and (Get-Date) -lt $deadline) {
      $procs | ForEach-Object { [void]$_.CloseMainWindow() }
      Start-Sleep -Milliseconds 500
    }
    if ((& $running).Count) { throw "Gall from $InstallDir is still running; close it and rerun with -NoBuild -Install" }

    # Only the packaged files: a `portable` marker and UserData beside the exe stay.
    Get-ChildItem $stage -File | Copy-Item -Destination $InstallDir -Force
    "Installed $target"

    Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
using System.Runtime.InteropServices.ComTypes;
using System.Text;
namespace GallPortable {
  [ComImport, Guid("000214F9-0000-0000-C000-000000000046"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  interface IShellLinkW {
    void GetPath([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder file, int cch, IntPtr fd, uint flags);
    void GetIDList(out IntPtr pidl);
    void SetIDList(IntPtr pidl);
    void GetDescription([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder name, int cch);
    void SetDescription([MarshalAs(UnmanagedType.LPWStr)] string name);
    void GetWorkingDirectory([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder dir, int cch);
    void SetWorkingDirectory([MarshalAs(UnmanagedType.LPWStr)] string dir);
    void GetArguments([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder args, int cch);
    void SetArguments([MarshalAs(UnmanagedType.LPWStr)] string args);
    void GetHotkey(out short hotkey);
    void SetHotkey(short hotkey);
    void GetShowCmd(out int cmd);
    void SetShowCmd(int cmd);
    void GetIconLocation([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder path, int cch, out int index);
    void SetIconLocation([MarshalAs(UnmanagedType.LPWStr)] string path, int index);
    void SetRelativePath([MarshalAs(UnmanagedType.LPWStr)] string path, uint reserved);
    void Resolve(IntPtr hwnd, uint flags);
    void SetPath([MarshalAs(UnmanagedType.LPWStr)] string file);
  }
  [StructLayout(LayoutKind.Sequential, Pack = 4)]
  struct PropertyKey { public Guid fmtid; public uint pid; }
  [StructLayout(LayoutKind.Sequential)]
  struct PropVariant { public ushort vt; ushort r1, r2, r3; public IntPtr p; IntPtr p2; }
  [ComImport, Guid("886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  interface IPropertyStore {
    void GetCount(out uint count);
    void GetAt(uint index, out PropertyKey key);
    void GetValue(ref PropertyKey key, out PropVariant value);
    void SetValue(ref PropertyKey key, ref PropVariant value);
    void Commit();
  }
  [ComImport, Guid("00021401-0000-0000-C000-000000000046")]
  class ShellLink {}
  public static class Shortcut {
    const ushort VT_LPWSTR = 31;
    static PropertyKey AppIdKey = new PropertyKey { fmtid = new Guid("9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3"), pid = 5 };
    [DllImport("ole32.dll")] static extern int PropVariantClear(ref PropVariant pv);

    // STGM_READ, or STGM_READWRITE so the property store accepts the AppUserModelID.
    static IShellLinkW Load(string lnk, bool write = false) {
      var link = (IShellLinkW)new ShellLink();
      ((IPersistFile)link).Load(lnk, write ? 2 : 0);
      return link;
    }
    public static string Target(string lnk) {
      var sb = new StringBuilder(1024);
      Load(lnk).GetPath(sb, sb.Capacity, IntPtr.Zero, 0);
      return sb.ToString();
    }
    public static string AppId(string lnk) {
      var pv = new PropVariant();
      ((IPropertyStore)Load(lnk)).GetValue(ref AppIdKey, out pv);
      try { return pv.vt == VT_LPWSTR ? Marshal.PtrToStringUni(pv.p) : null; }
      finally { PropVariantClear(ref pv); }
    }
    public static void Write(string lnk, string exe, string appId, bool existing) {
      var link = existing ? Load(lnk, true) : (IShellLinkW)new ShellLink();
      link.SetPath(exe);
      link.SetWorkingDirectory(System.IO.Path.GetDirectoryName(exe));
      link.SetIconLocation(exe, 0);
      if (!existing) link.SetDescription("Gall file manager");
      var pv = new PropVariant { vt = VT_LPWSTR, p = Marshal.StringToCoTaskMemUni(appId) };
      try {
        var store = (IPropertyStore)link;
        store.SetValue(ref AppIdKey, ref pv);
        store.Commit();
      } finally { PropVariantClear(ref pv); }
      ((IPersistFile)link).Save(lnk, true);
    }
  }
}
"@

    # Same AppUserModelID as src-tauri/src/winapp.rs, so a pin of the running window uses this shortcut.
    $appId = "org.gall.app"
    $startLnk = Join-Path ([Environment]::GetFolderPath("Programs")) "Gall.lnk"
    [GallPortable.Shortcut]::Write($startLnk, $target, $appId, (Test-Path $startLnk))
    "Start menu shortcut: $startLnk"

    $pinDir = Join-Path $env:APPDATA "Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"
    $pins = @(Get-ChildItem $pinDir -Filter *.lnk -ErrorAction SilentlyContinue | Where-Object {
        try {
          [GallPortable.Shortcut]::AppId($_.FullName) -eq $appId -or
            (Split-Path -Leaf ([GallPortable.Shortcut]::Target($_.FullName))) -ieq "gall.exe"
        } catch { $false }
      })
    foreach ($pin in $pins) {
      [GallPortable.Shortcut]::Write($pin.FullName, $target, $appId, $true)
      "Taskbar pin now opens $target ($($pin.Name))"
    }
    # Pins and shortcuts show the exe's icon from the shell cache: refresh it for the new build.
    & "$env:SystemRoot\System32\ie4uinit.exe" -show
    if (-not $pins.Count) {
      Start-Process $target
      "No Gall pin on the taskbar yet: Gall is starting, right-click its taskbar icon > Pin to taskbar. Later installs keep that pin."
    }
  }
} finally {
  if ($restoreBin) { $env:GALL_QUICKSHARE_BIN = $previousBin }
  Pop-Location
}
