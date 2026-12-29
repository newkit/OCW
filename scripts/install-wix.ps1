# The WiX Toolset for the Windows installer (spec 11.7), portable, without
# administrator rights: .NET's SDK zip, WiX and its dialogs, each pinned by
# version and SHA-256 and unpacked into a folder of its own. Called by
# `make deps-windows-installer MACHINE=...`; scripts/release-windows.ps1 asks
# it for the paths. Nothing is registered, no PATH is changed; to remove it,
# delete the folder.
#
#   powershell -ExecutionPolicy Bypass -File scripts\install-wix.ps1 [-Check]
#
# Prints three lines: dotnet=..., wix=... (wix.dll, run by dotnet), ui=...
# (the dialogs' extension). -Check downloads nothing: exit 1 when something
# is missing.
#
# WiX 5.0.2, MS-RL. Not 6 or later: their maintainers ask companies for a
# maintenance fee (spec 11.7 Q1). 5 gets no fixes any more since February
# 2026; the sources use nothing that 6 could not build.
param([switch]$Check, [string]$Dir = '')
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$pins = @(
    @{ Name = 'dotnet-sdk-10.0.405'; Probe = 'dotnet.exe'
       Url = 'https://builds.dotnet.microsoft.com/dotnet/Sdk/10.0.405/dotnet-sdk-10.0.405-win-x64.zip'
       Sha256 = 'd88229e853e254122027af63a802d62bbc70e3e83779b1a7adfebb00def9c794' },
    @{ Name = 'wix-5.0.2'; Probe = 'tools\net6.0\any\wix.dll'
       Url = 'https://api.nuget.org/v3-flatcontainer/wix/5.0.2/wix.5.0.2.nupkg'
       Sha256 = 'f30ef0c74e2a986126539c5780be93ac24e8136eaf723b1937b26272703ae173' },
    @{ Name = 'wix-ui-5.0.2'; Probe = 'wixext5\WixToolset.UI.wixext.dll'
       Url = 'https://api.nuget.org/v3-flatcontainer/wixtoolset.ui.wixext/5.0.2/wixtoolset.ui.wixext.5.0.2.nupkg'
       Sha256 = '5ef2c707614b9f70b6bbadd2d4abcb4124efee215e9b16bfbc80113079a604c7' }
)

# Beside the toolchain where that was moved off C:
# (scripts/windows-move-toolchain.ps1), else in the user's folder.
if (-not $Dir) {
    $Dir = if ($env:CARGO_HOME -and (Split-Path $env:CARGO_HOME -Leaf) -eq 'cargo') {
        Join-Path (Split-Path $env:CARGO_HOME) 'wix'
    } else { Join-Path $env:USERPROFILE '.local\wix' }
}
Add-Type -AssemblyName System.IO.Compression.FileSystem
$found = @()
foreach ($p in $pins) {
    $home1 = Join-Path $Dir $p.Name
    $probe = Join-Path $home1 $p.Probe
    if (-not (Test-Path -LiteralPath $probe)) {
        if ($Check) { Write-Output "missing: $($p.Name) (make deps-windows-installer MACHINE=...)"; exit 1 }
        New-Item -ItemType Directory -Force -Path $Dir | Out-Null
        $zip = Join-Path $Dir "$($p.Name).$PID.part"
        $new = Join-Path $Dir "$($p.Name).$PID.new"
        try {
            Write-Output "fetching $($p.Name)"
            (New-Object Net.WebClient).DownloadFile($p.Url, $zip)
            $got = (Get-FileHash -Algorithm SHA256 -LiteralPath $zip).Hash.ToLowerInvariant()
            if ($got -ne $p.Sha256) { throw "$($p.Name): SHA-256 $got, expected $($p.Sha256)" }
            [IO.Compression.ZipFile]::ExtractToDirectory($zip, $new)
            Move-Item -LiteralPath $new -Destination $home1
        } finally {
            Remove-Item -Force -LiteralPath $zip -ErrorAction SilentlyContinue
            if (Test-Path -LiteralPath $new) { Remove-Item -Recurse -Force -LiteralPath $new }
        }
    }
    $found += $probe
}
Write-Output "dotnet=$($found[0])"
Write-Output "wix=$($found[1])"
Write-Output "ui=$($found[2])"
