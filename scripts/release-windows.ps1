# The Windows files of a release (spec 11.3 *Windows zip*, 11.7), built on the
# Windows build machine from a checkout of the "Release X.Y.Z" commit:
#
#   OCW_REMOTE_JOBS=2 scripts/remote.sh Win11Builder run `
#     'powershell -NoProfile -ExecutionPolicy Bypass -File scripts\release-windows.ps1'
#
# Once before: make deps-windows-installer MACHINE=Win11Builder (WiX).
# Writes into -Out (default target\release-windows):
#
#   OpenCyclingWorld-VERSION-SHA-windows-x86_64\      the staged folder
#   OpenCyclingWorld-VERSION-SHA-windows-x86_64.zip   portable
#   OpenCyclingWorld-VERSION-SHA-windows-x86_64.msi   the installer
#   SHA256SUMS                                        of the zip and the MSI
#
# Both are made from the one staged folder; packaging\windows\layout.txt says
# what is in it. The MSI has ocw-uninstall.exe besides (the page of Settings >
# Apps), and is checked against the folder afterwards, file by file.
#
#   -SkipBuild       take target\release and assets\materials as they are
#   -AllowDirty      a test build from a changed tree (never a release)
#   -VoiceServer     with livekit-server.exe (scripts/fetch-livekit-server.sh
#                    windows-amd64, put into target\voice-server\windows-amd64)
#   -MsiOnly         only the MSI, from the folder staged before (tests)
#   -TestVersion     X.Y.Z for the MSI alone, named ...-test-X.Y.Z.msi (tests of
#                    the upgrade); English only, so that the next version, in
#                    German on our machine, meets one of another language
#
# One MSI for both languages: English, with the German one embedded as a
# transform that Windows Installer applies by itself where Windows' display
# language is German. Texts only, so both are the same product.
param(
    [string]$Out = 'target\release-windows',
    [switch]$SkipBuild,
    [switch]$AllowDirty,
    [switch]$VoiceServer,
    [switch]$MsiOnly,
    [string]$TestVersion = ''
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
Set-Location -LiteralPath (Join-Path $PSScriptRoot '..')
$root = (Get-Location).Path
$t0 = Get-Date
function Step([string]$s) { Write-Output ("[{0,5:N0} s] {1}" -f ((Get-Date) - $t0).TotalSeconds, $s) }

# Runs a program; its stderr is progress, not an error (PowerShell 5 would
# stop at the first line).
function Run([string]$exe, [string[]]$arguments) {
    $old = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try { & $exe @arguments 2>&1 | ForEach-Object { "$_" } } finally { $ErrorActionPreference = $old }
    if ($LASTEXITCODE -ne 0) { throw "$(Split-Path $exe -Leaf) failed ($LASTEXITCODE)" }
}

# ---- Version and commit ----------------------------------------------------
$toml = [IO.File]::ReadAllText((Join-Path $root 'Cargo.toml'))
if ($toml -notmatch '(?ms)^\[workspace\.package\].*?^version\s*=\s*"(\d+\.\d+\.\d+)"') { throw 'no X.Y.Z version in Cargo.toml' }
$version = $Matches[1]
$sha = if ($env:OCW_SHA) { $env:OCW_SHA } elseif ($env:OCW_BUILD_ID) { $env:OCW_BUILD_ID } else { 'nogit' }
if (($sha -like '*-dirty' -or $sha -eq 'nogit') -and -not $AllowDirty) { throw "refusing a release from a changed tree ($sha)" }
# MSI's rule: 255.255.65535, compared by these three numbers only.
$n = $version.Split('.') | ForEach-Object { [int]$_ }
if ($n[0] -gt 255 -or $n[1] -gt 255 -or $n[2] -gt 65535) { throw "$version is no MSI version" }

$Out = if ([IO.Path]::IsPathRooted($Out)) { $Out } else { Join-Path $root $Out }
New-Item -ItemType Directory -Force -Path $Out | Out-Null
$base = "OpenCyclingWorld-$version-$sha-windows-x86_64"
$stage = Join-Path $Out $base
$release = Join-Path $root 'target\release'

# ---- Build -----------------------------------------------------------------
if (-not $SkipBuild -and -not $MsiOnly) {
    Step "cargo build ($version, $sha)"
    Run 'cargo' @('build', '--release', '-p', 'ocw-desktop', '-p', 'ocw-server', '-p', 'world-builder',
        '-p', 'ocw-studio', '-p', 'ocw-uninstall', '--features', 'ocw-desktop/voice')
    Step 'material library'
    Run 'cargo' @('run', '-q', '--release', '-p', 'ocw-assets', '--', 'materials', 'fetch')
    # What others wrote: the crates in our programs, and what is no crate.
    # WebRTC's text is beside the library its crate downloaded.
    Step 'third-party notices'
    $webrtc = @(Get-ChildItem -Path (Join-Path $release 'build\scratch-*\out\livekit_webrtc\livekit\*\*\LICENSE.md') -ErrorAction SilentlyContinue |
            Sort-Object LastWriteTime | Select-Object -Last 1)
    if ($webrtc.Count -ne 1) { throw 'the licences of WebRTC are not where its crate puts them' }
    $fonts = Join-Path $root 'crates\ocw-render\assets\fonts'
    Run 'cargo' @('run', '-q', '--release', '-p', 'ocw-notices', '--', '--out', (Join-Path $release 'THIRD-PARTY-NOTICES.txt'),
        '--target', 'x86_64-pc-windows-msvc', '--features', 'ocw-desktop/voice',
        '--package', 'ocw-desktop', '--package', 'ocw-server', '--package', 'world-builder',
        '--package', 'ocw-studio', '--package', 'ocw-uninstall',
        '--extra', "WebRTC (voice)=$($webrtc[0].FullName)",
        '--extra', "Fira Mono (font)=$fonts\OFL.txt", '--extra', "Oswald (font)=$fonts\OFL-Oswald.txt",
        '--extra', "Noto Color Emoji (font)=$fonts\OFL-NotoColorEmoji.txt")
}

# ---- Stage -----------------------------------------------------------------
$rows = Get-Content (Join-Path $root 'packaging\windows\layout.txt') |
    Where-Object { $_ -and $_ -notlike '#*' } | ForEach-Object {
        $f = $_ -split '\s+'
        if ($f.Count -ne 3) { throw "layout.txt: $_" }
        [pscustomobject]@{ Optional = $f[0].StartsWith('?'); As = $f[1].Replace('/', '\'); From = $f[2].Replace('/', '\') }
    }
if (-not $MsiOnly) {
    Step "stage $base"
    if (Test-Path -LiteralPath $stage) { Remove-Item -Recurse -Force -LiteralPath $stage }
    foreach ($r in $rows) {
        if ($r.Optional -and -not $VoiceServer) { Write-Output "  left out: $($r.As) (-VoiceServer)"; continue }
        $dir = Join-Path $stage (Split-Path $r.As)
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
        $files = @(Get-Item -Path (Join-Path $root $r.From) -ErrorAction SilentlyContinue)
        if ($files.Count -eq 0) { throw "nothing to stage for $($r.From)" }
        foreach ($f in $files) {
            Copy-Item -LiteralPath $f.FullName -Destination (Join-Path $dir $f.Name)
        }
    }
}
$staged = @(Get-ChildItem -Recurse -File -LiteralPath $stage)
$bad = @($staged | Where-Object { $_.Name -match '(?i)gobold|\.(otf|ttf|woff2?|ocwpkg)$' -or $_.Name -in 'secrets.toml', 'ocw.toml' })
if ($bad.Count) { throw "never in a release: $($bad.Name -join ', ')" }

if (-not $MsiOnly) {
    Step 'zip'
    Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
    $zip = "$stage.zip"
    Remove-Item -Force -LiteralPath $zip -ErrorAction SilentlyContinue
    # Entry by entry: CreateFromDirectory writes `\` into the names under
    # Windows PowerShell, and other systems unpack that without folders.
    $names = @($staged | ForEach-Object { "$base/" + $_.FullName.Substring($stage.Length + 1).Replace('\', '/') })
    $z = [IO.Compression.ZipFile]::Open($zip, 'Create')
    try {
        for ($i = 0; $i -lt $staged.Count; $i++) {
            [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($z, $staged[$i].FullName, $names[$i], [IO.Compression.CompressionLevel]::Optimal)
        }
    } finally { $z.Dispose() }
    $z = [IO.Compression.ZipFile]::OpenRead($zip)
    try { $in = @($z.Entries | ForEach-Object { "$($_.FullName) $($_.Length)" }) } finally { $z.Dispose() }
    $want = @(for ($i = 0; $i -lt $staged.Count; $i++) { "$($names[$i]) $($staged[$i].Length)" })
    if (($in -match '\\') -or (Compare-Object $in $want)) { throw 'the zip is not the staged folder' }
}

# ---- MSI -------------------------------------------------------------------
$tool = @{}
& (Join-Path $PSScriptRoot 'install-wix.ps1') -Check | ForEach-Object {
    $k, $v = $_ -split '=', 2
    if (-not $v) { throw $_ }
    $tool[$k] = $v
}
$env:DOTNET_CLI_TELEMETRY_OPTOUT = '1'
$env:DOTNET_NOLOGO = '1'
$env:DOTNET_ROOT = Split-Path $tool['dotnet']

$work = Join-Path $Out 'msi-work'
if (Test-Path -LiteralPath $work) { Remove-Item -Recurse -Force -LiteralPath $work }
New-Item -ItemType Directory -Force -Path $work | Out-Null

# The pages' pictures from the logo: a banner (right end) and the first and
# last page's left side, on white, as WiX's dialogs expect them.
Add-Type -AssemblyName System.Drawing
function Art([string]$file, [int]$w, [int]$h, [Drawing.Rectangle]$at, [int]$side) {
    $b = New-Object Drawing.Bitmap($w, $h, [Drawing.Imaging.PixelFormat]::Format24bppRgb)
    $g = [Drawing.Graphics]::FromImage($b)
    $logo = [Drawing.Image]::FromFile((Join-Path $root 'artwork\logos\ocw-512.png'))
    try {
        $g.Clear([Drawing.Color]::White)
        if ($side) {
            $fill = New-Object Drawing.SolidBrush([Drawing.Color]::FromArgb(232, 240, 247))
            $g.FillRectangle($fill, 0, 0, $side, $h)
            $fill.Dispose()
        }
        $g.InterpolationMode = 'HighQualityBicubic'
        $g.DrawImage($logo, $at)
        $b.Save($file, [Drawing.Imaging.ImageFormat]::Bmp)
    } finally { $logo.Dispose(); $g.Dispose(); $b.Dispose() }
}
Art (Join-Path $work 'banner.bmp') 493 58 (New-Object Drawing.Rectangle(438, 5, 48, 48)) 0
Art (Join-Path $work 'dialog.bmp') 493 312 (New-Object Drawing.Rectangle(18, 24, 128, 128)) 164

$msiVersion = if ($TestVersion) { $TestVersion } else { $version }
$msi = if ($TestVersion) { Join-Path $Out "$base-test-$TestVersion.msi" } else { "$stage.msi" }
Remove-Item -Force -LiteralPath $msi -ErrorAction SilentlyContinue
$sizeKB = [int](($staged | Measure-Object Length -Sum).Sum / 1KB)
$voice = if (Test-Path -LiteralPath (Join-Path $stage 'livekit-server.exe')) { '1' } else { '0' }
$product = [guid]::NewGuid().ToString().ToUpperInvariant()
$src = Join-Path $root 'packaging\windows'
function Wix([string]$culture, [int]$lang, [string]$compression, [string]$to) {
    Step "wix build $culture"
    Run $tool['dotnet'] @($tool['wix'], 'build', (Join-Path $src 'OpenCyclingWorld.wxs'), (Join-Path $src 'Ui.wxs'),
        '-arch', 'x64', '-culture', $culture, '-loc', (Join-Path $src "$culture.wxl"), '-ext', $tool['ui'],
        '-d', "Version=$msiVersion", '-d', "Display=$msiVersion ($sha)", '-d', "ProductCode=$product",
        '-d', "Language=$lang", '-d', "Stage=$stage", '-d', "Setup=$release", '-d', "Art=$work",
        '-d', "SizeKB=$sizeKB", '-d', "VoiceServer=$voice", '-d', "Compression=$compression",
        '-pdbtype', 'none', '-intermediatefolder', (Join-Path $work $culture), '-o', $to)
}
$en = Join-Path $work 'en.msi'
$de = Join-Path $work 'de.msi'
Wix 'en-US' 1033 $(if ($TestVersion) { 'low' } else { 'high' }) $en
Add-Type -Path (Join-Path $src 'Msi.cs')
if (-not $TestVersion) {
    # Only its texts are used: its cabinet need not be packed.
    Wix 'de-DE' 1031 'none' $de

    # ---- German as an embedded transform -----------------------------------
    Step 'embed German'
    [OcwMsi]::Embed($en, $de, (Join-Path $work 'de.mst'), '1031')
}

# ---- What was packed is what was staged ------------------------------------
Step 'check the MSI against the folder'
# File name (short|long), size, folder; the folders are the install folder
# and materials.
$packed = @{}
foreach ($r in [OcwMsi]::Query($en, $null, 'SELECT `File`.`FileName`, `File`.`FileSize`, `Component`.`Directory_` FROM `File`, `Component` WHERE `File`.`Component_` = `Component`.`Component`', 3)) {
    $dir = switch ($r[2]) { 'INSTALLFOLDER' { '' } 'MATERIALS' { 'materials\' } default { throw "a file in $($r[2])" } }
    $packed[$dir + $r[0].Split('|')[-1]] = [long]$r[1]
}
$want = @{ 'ocw-uninstall.exe' = (Get-Item -LiteralPath (Join-Path $release 'ocw-uninstall.exe')).Length }
foreach ($f in $staged) { $want[$f.FullName.Substring($stage.Length + 1)] = $f.Length }
$wrong = @($want.Keys | Where-Object { $packed[$_] -ne $want[$_] }) + @($packed.Keys | Where-Object { -not $want.ContainsKey($_) })
if ($wrong.Count) { throw "the MSI is not the staged folder: $($wrong -join ', ')" }
Step "$($packed.Count) files packed, as staged and ocw-uninstall.exe"

Move-Item -LiteralPath $en -Destination $msi
Remove-Item -Recurse -Force -LiteralPath $work

# ---- Checksums -------------------------------------------------------------
if (-not $TestVersion) {
    $sums = foreach ($f in "$stage.zip", $msi) {
        '{0}  {1}' -f (Get-FileHash -Algorithm SHA256 -LiteralPath $f).Hash.ToLowerInvariant(), (Split-Path $f -Leaf)
    }
    [IO.File]::WriteAllText((Join-Path $Out 'SHA256SUMS'), (($sums -join "`n") + "`n"))
    $sums
}
Get-ChildItem -File -LiteralPath $Out | ForEach-Object { '{0,12:N0}  {1}' -f $_.Length, $_.Name }
Step 'done'
