# Tries the Windows installer on a Windows machine (spec 11.7), as the build
# account, without a desktop and without administrator rights:
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\windows-installer-test.ps1 `
#     -Dir target\release-windows -Out test-output\windows-installer [-Only package,...]
#
# -Dir is what release-windows.ps1 wrote (the staged folder, the MSI and, for
# `install`, a second MSI made with -TestVersion). Parts:
#
#   package   the MSI's tables, its two languages, and what it would do with
#             given properties, worked out in memory (nothing is installed)
#   programs  the staged folder made read-only: the programs start from it
#   data      ocw-uninstall.exe on made-up data in this account's real folders,
#             with every choice; what was there is set aside first, put back
#             afterwards and compared byte for byte
#   pages     the installer's pages, clicked through up to the last click
#             before anything is installed; one picture each
#   ask       the uninstall page with its boxes, over made-up data
#   install   the whole cycle: install, repair, features, upgrade over a
#             running program, refused downgrade, uninstall. It needs Windows
#             Installer's service, which Windows does not let a non-administrator
#             use over SSH (error 1601): then the part says NOT RUN. In a
#             desktop session of the account it runs (scripts\win-gui-run.ps1).
#   allusers  as an administrator only: an installation for all users, its
#             silent upgrade and its removal. Not asked for by default.
#
# Only by hand, on a desktop: the pages over an installation for all users
# with changed features (the game server on, OCW Studio off): the third page
# has to show the same choice.
#
# Exit code 0: every part that ran is fine. A part that could not run is
# named on the last lines and is never counted as passed.
param(
    [string]$Dir = 'target\release-windows',
    [string]$Out = 'test-output\windows-installer',
    [string]$Only = 'package,programs,data,pages,ask,install'
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
Set-Location -LiteralPath (Join-Path $PSScriptRoot '..')
$root = (Get-Location).Path
$Dir = (Resolve-Path -LiteralPath $Dir).Path
New-Item -ItemType Directory -Force -Path $Out | Out-Null
$Out = (Resolve-Path -LiteralPath $Out).Path
$parts = $Only -split ','
$script:failed = 0
$script:notRun = @()

function Check([bool]$ok, [string]$what) {
    if ($ok) { Write-Output "  ok    $what" } else { $script:failed++; Write-Output "  FAIL  $what" }
}
function Same($got, $want, [string]$what) {
    $g = @($got) -join ' | '; $w = @($want) -join ' | '
    if ($g -ceq $w) { Check $true $what } else { Check $false "$what`n          got  $g`n          want $w" }
}

$msi = @(Get-ChildItem -File -LiteralPath $Dir -Filter '*-windows-x86_64.msi')
if ($msi.Count -ne 1) { throw "one installer expected in $Dir, found $($msi.Count)" }
$msi = $msi[0].FullName
$stage = $msi.Substring(0, $msi.Length - 4)
$older = @(Get-ChildItem -File -LiteralPath $Dir -Filter '*-test-*.msi' | ForEach-Object FullName)
$setup = Join-Path $root 'target\release\ocw-uninstall.exe'
Add-Type -Path (Join-Path $root 'packaging\windows\Msi.cs')

# A program without a window, its output and exit code; ended after $limit s.
function Start-Quiet([string]$exe, [string]$arguments, [int]$limit = 60, [hashtable]$env = @{}) {
    $i = New-Object Diagnostics.ProcessStartInfo($exe, $arguments)
    $i.UseShellExecute = $false; $i.CreateNoWindow = $true
    $i.RedirectStandardOutput = $true; $i.RedirectStandardError = $true
    $i.WorkingDirectory = Split-Path $exe
    foreach ($k in $env.Keys) { $i.EnvironmentVariables[$k] = $env[$k] }
    $p = [Diagnostics.Process]::Start($i)
    $so = $p.StandardOutput.ReadToEndAsync(); $se = $p.StandardError.ReadToEndAsync()
    $ended = $p.WaitForExit($limit * 1000)
    if (-not $ended) { $p.Kill(); $p.WaitForExit() }
    [pscustomobject]@{ Code = $p.ExitCode; Ended = $ended; Text = $so.Result + $se.Result }
}

# ===== package ==============================================================
if ('package' -in $parts) {
    Write-Output 'package'
    $q = { param($t, $sql, $n) , [OcwMsi]::Query($msi, $t, $sql, $n) }
    $prop = @{}; foreach ($r in (& $q $null 'SELECT `Property`, `Value` FROM `Property`' 2)) { $prop[$r[0]] = $r[1] }
    $version = (Split-Path $msi -Leaf) -replace '^OpenCyclingWorld-(\d+\.\d+\.\d+)-.*', '$1'
    Same $prop.ProductVersion $version 'version'
    Same $prop.Manufacturer 'newk it GmbH' 'publisher'
    Same $prop.UpgradeCode '{845139E5-1148-4CD4-AB06-D7854495624C}' 'UpgradeCode'
    Same @($prop.ALLUSERS, $prop.MSIINSTALLPERUSER) @('2', '1') 'per user unless asked otherwise'
    Same ([OcwMsi]::Summary($msi, 7)) 'x64;1033,1031' 'one package, English and German'

    foreach ($l in @(@($null, '1033', 'For whom?', '&Next'), @(':1031', '1031', "F$([char]252)r wen?", '&Weiter'))) {
        $name = if ($l[0]) { 'German' } else { 'English' }
        $lang = (& $q $l[0] "SELECT ``Value`` FROM ``Property`` WHERE ``Property`` = 'ProductLanguage'" 1)[0][0]
        $title = (& $q $l[0] "SELECT ``Text`` FROM ``Control`` WHERE ``Dialog_`` = 'OcwScopeDlg' AND ``Control`` = 'Title'" 1)[0][0]
        $next = (& $q $l[0] "SELECT ``Text`` FROM ``Control`` WHERE ``Dialog_`` = 'WelcomeDlg' AND ``Control`` = 'Next'" 1)[0][0]
        Same @($lang, ($title -replace '^\{.*?\}', ''), $next) @($l[1], $l[2], $l[3]) "$name texts"
        $code = (& $q $l[0] "SELECT ``Value`` FROM ``Property`` WHERE ``Property`` = 'ProductCode'" 1)[0][0]
        Same $code $prop.ProductCode "$name is the same product"
    }

    # An update finds what is installed whatever language it was installed in.
    foreach ($t in $null, ':1031') {
        $rows = & $q $t 'SELECT `UpgradeCode`, `Language`, `ActionProperty` FROM `Upgrade`' 3
        $name = if ($t) { 'German' } else { 'English' }
        Same @($rows | ForEach-Object { "$($_[0])[$($_[1])]$($_[2])" } | Sort-Object) @("$($prop.UpgradeCode)[]WIX_DOWNGRADE_DETECTED", "$($prop.UpgradeCode)[]WIX_UPGRADE_DETECTED") "$name looks for every language"
    }
    # On the pages the scope is known before older versions are looked for.
    $ui = @{}; foreach ($r in (& $q $null 'SELECT `Action`, `Sequence`, `Condition` FROM `InstallUISequence`' 3)) { $ui[$r[0]] = $r }
    $order = 'AppSearch', 'ScopeOfInstalled', 'AllUsersThere', 'NotPerUserThere', 'FindRelatedProducts', 'MigrateFeatureStates', 'WelcomeDlg'
    Same @($order | Sort-Object { [int]$ui[$_][1] }) $order 'pages: scope, older versions, their features, first page'
    $scope = 'ScopeOfInstalled', 'AllUsersThere', 'NotPerUserThere'
    $ask = 'prop:ALLUSERS', 'prop:MSIINSTALLPERUSER', 'prop:OCWSCOPE'
    Same ([OcwMsi]::Plan($msi, @('OCWFOLDERALL=C:\There\'), $scope, $ask)) @('1', '', 'all') 'an installation for all users is updated for all users'
    foreach ($c in @(@('OCWFOLDERALL=C:\There\', 1, 'installed for all'), @('OCWFOLDERME=C:\There\', 0, 'installed for me'), @('OCWFOLDERME=', 0, 'nothing installed'))) {
        Same ([OcwMsi]::Plan($msi, @($c[0]), @(), @("if:$($ui['ScopeOfInstalled'][2])"))) @($c[1]) "  only then: $($c[2])"
    }

    # The zip: names with / and the same files.
    $zip = "$stage.zip"
    if (Test-Path -LiteralPath $zip) {
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $z = [IO.Compression.ZipFile]::OpenRead($zip)
        try { $names = @($z.Entries | ForEach-Object FullName) } finally { $z.Dispose() }
        Check (-not ($names -match '\\') -and ($names -contains "$(Split-Path $stage -Leaf)/materials/CREDITS.md")) "zip: $($names.Count) names with /"
    } else { Check $false 'the zip is there' }
    $notices = Get-Content -Raw -LiteralPath (Join-Path $stage 'THIRD-PARTY-NOTICES.txt')
    Check (($notices -match '(?m)^bevy \d') -and ($notices -match '(?m)^livekit \d') -and ($notices -match 'For: WebRTC')) "third-party notices: $([int]($notices.Length / 1000)) KB"

    $cost = 'CostInitialize', 'FileCost', 'CostFinalize'
    $what = 'feature:Game', 'feature:DesktopShortcut', 'feature:Studio', 'feature:Server' # 3: installed, -1: not chosen
    $mine = Join-Path $env:LOCALAPPDATA 'Programs\Open Cycling World\'
    $all = Join-Path $env:ProgramFiles 'Open Cycling World\'
    $there0 = Join-Path $env:LOCALAPPDATA 'There\'
    Same ([OcwMsi]::Plan($msi, @(), $cost, $what)) @(3, 3, 3, -1) 'default: game, shortcut and Studio, no server'
    Same ([OcwMsi]::Plan($msi, @('ADDLOCAL=Game'), $cost, $what)) @(3, -1, -1, -1) 'ADDLOCAL=Game'
    Same ([OcwMsi]::Plan($msi, @('ADDLOCAL=Game,DesktopShortcut,Studio,Server'), $cost, $what)) @(3, 3, 3, 3) 'all features'
    Same ([OcwMsi]::Plan($msi, @(), $cost, @('folder:INSTALLFOLDER'))) @($mine) 'folder per user'
    Same ([OcwMsi]::Plan($msi, @('ALLUSERS=1', 'MSIINSTALLPERUSER='), $cost, @('folder:INSTALLFOLDER'))) @($all) 'folder for all users'
    Same ([OcwMsi]::Plan($msi, @("OCWFOLDERME=$there0"), @('KeepFolderMe') + $cost, @('folder:INSTALLFOLDER'))) @($there0) "an update keeps the installed version's folder"

    # The condition of the step that deletes a rider's data, as packed.
    $seq = & $q $null "SELECT ``Condition``, ``Sequence`` FROM ``InstallExecuteSequence`` WHERE ``Action`` = 'DeleteData'" 2
    foreach ($c in @(@('REMOVE=ALL', 1, 'uninstall'), @('REMOVE=', 0, 'install, repair'), @('REMOVE=Studio', 0, 'a feature removed'),
            @('REMOVE=ALL;UPGRADINGPRODUCTCODE={845139E5-1148-4CD4-AB06-D7854495624C}', 0, 'the old version removed by an update'))) {
        Same ([OcwMsi]::Plan($msi, $c[0].Split(';'), @(), @("if:$($seq[0][0])"))) @($c[1]) "deletes data: $($c[2])"
    }
    $end = (& $q $null "SELECT ``Sequence`` FROM ``InstallExecuteSequence`` WHERE ``Action`` = 'InstallFinalize'" 1)[0][0]
    Check ([int]$seq[0][1] -lt [int]$end) 'before InstallFinalize'
    # Commit (512), an exe in the package (2), its result ignored (64), as the user (no 2048).
    $type = (& $q $null "SELECT ``Type`` FROM ``CustomAction`` WHERE ``Action`` = 'DeleteData'" 1)[0][0]
    Same ([int]$type) (1024 + 512 + 64 + 2) 'only after a removal that succeeded, as the user'
    $down = & $q $null 'SELECT `Condition` FROM `LaunchCondition`' 1
    Check ([bool]($down | Where-Object { $_[0] -like '*WIX_DOWNGRADE_DETECTED*' })) 'an older version refuses'
}

# ===== programs =============================================================
if ('programs' -in $parts) {
    Write-Output 'programs'
    $ro = Join-Path $Out 'read-only folder'
    $own = Join-Path $Out 'own-folders'
    if (Test-Path -LiteralPath $ro) { icacls $ro /reset /t /q | Out-Null; Remove-Item -Recurse -Force -LiteralPath $ro }
    New-Item -ItemType Directory -Force -Path $own | Out-Null
    Copy-Item -Recurse -LiteralPath $stage -Destination $ro
    $me = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    $before = @(Get-ChildItem -Recurse -File -LiteralPath $ro | ForEach-Object { "$($_.FullName) $($_.Length) $($_.LastWriteTimeUtc.Ticks)" })
    try {
        # Writing and creating denied, as in Program Files.
        icacls $ro /deny "*${me}:(OI)(CI)(WD,AD,WEA,WA,DC)" /q | Out-Null
        $wrote = $true; try { [IO.File]::WriteAllText((Join-Path $ro 'x.txt'), 'x') } catch { $wrote = $false }
        Check (-not $wrote) 'the folder is read-only'
        $env2 = @{ OCW_AUDIO = 'off'; OCW_HOME = $own; OCW_CONFIG_DIR = (Join-Path $own 'config'); OCW_DATA_DIR = (Join-Path $own 'data'); OCW_ACTIVITIES_DIR = (Join-Path $own 'Activities'); OCW_WORLD_CACHE = (Join-Path $own 'worlds') }
        foreach ($p in 'ocw-desktop.exe --version', 'ocw-studio.exe --version', 'ocw-server.exe --version', 'world-builder.exe --help') {
            $exe, $arg = $p -split ' '
            $r = Start-Quiet (Join-Path $ro $exe) $arg 60 $env2
            Check ($r.Ended -and $r.Code -eq 0) "$p  ->  $(($r.Text.Trim() -split "`n")[0].Trim())"
        }
        $r = Start-Quiet (Join-Path $ro 'ocw-server.exe') '--bots 3 --seconds 5' 60 $env2
        Check ($r.Ended -and $r.Code -eq 0) "ocw-server.exe rides 3 bots for 5 s"
        $r.Text.Trim() -split "`n" | Select-Object -Last 3 | ForEach-Object { "          $($_.Trim())" }
        # The game's own word on where it takes its surfaces from.
        $r = Start-Quiet (Join-Path $ro 'ocw-desktop.exe') '--help' 60 $env2
        Check ($r.Code -eq 0) 'ocw-desktop.exe --help'
        $after = @(Get-ChildItem -Recurse -File -LiteralPath $ro | ForEach-Object { "$($_.FullName) $($_.Length) $($_.LastWriteTimeUtc.Ticks)" })
        Check (-not (Compare-Object $before $after)) 'nothing in the folder changed'
    } finally {
        icacls $ro /reset /t /q | Out-Null
        Remove-Item -Recurse -Force -LiteralPath $ro
        Remove-Item -Recurse -Force -LiteralPath $own
    }
}

# ===== the account's own data, set aside ====================================
$homeDir = [Environment]::GetFolderPath('UserProfile')
$roaming = [Environment]::GetFolderPath('ApplicationData')
$local = [Environment]::GetFolderPath('LocalApplicationData')
$ours = @((Join-Path $homeDir 'OCW'), (Join-Path $homeDir 'Activities\OCW'), (Join-Path $roaming 'ocw'), (Join-Path $local 'ocw'))
$mark = '.set-aside-by-installer-test'

# Every file with its size, time and SHA-256, every folder.
function Fingerprint([string]$dir) {
    if (-not (Test-Path -LiteralPath $dir)) { return @("$dir is not there") }
    @(Get-ChildItem -Recurse -Force -LiteralPath $dir | ForEach-Object {
            $rel = $_.FullName.Substring($dir.Length)
            if ($_.PSIsContainer) { "$rel\" }
            else { "$rel $($_.Length) $($_.LastWriteTimeUtc.Ticks) $((Get-FileHash -Algorithm SHA256 -LiteralPath $_.FullName).Hash)" }
        } | Sort-Object)
}
function Set-Aside {
    foreach ($d in $ours) { if (Test-Path -LiteralPath "$d$mark") { throw "an earlier run left $d$mark - put it back by hand first" } }
    $script:was = @{}
    foreach ($d in $ours) { $script:was[$d] = @(Fingerprint $d) }
    $moved = @()
    try {
        foreach ($d in $ours) { if (Test-Path -LiteralPath $d) { [IO.Directory]::Move($d, "$d$mark"); $moved += $d } }
    } catch {
        # One is in use: nothing is tried, all are back where they were.
        foreach ($d in $moved) { [IO.Directory]::Move("$d$mark", $d) }
        throw
    }
}
function Put-Back {
    foreach ($d in $ours) {
        if (Test-Path -LiteralPath "$d$mark") {
            # Only made-up data of this run is there now.
            if (Test-Path -LiteralPath $d) { Remove-Item -Recurse -Force -LiteralPath $d }
            [IO.Directory]::Move("$d$mark", $d)
        } elseif (Test-Path -LiteralPath $d) { Remove-Item -Recurse -Force -LiteralPath $d }
        $n = @($script:was[$d]).Count
        Check (-not (Compare-Object $script:was[$d] @(Fingerprint $d))) "put back unchanged: $($d.Replace($homeDir, '~')) ($n entries)"
    }
}
# One file of every kind, and what must never go.
$world = "$roaming\ocw\worlds\europe\liechtenstein\14"
$sample = [ordered]@{
    rides = "$homeDir\OCW\Activities\2026-12-28\ride.fit", "$homeDir\OCW\Profiles\ada.toml", "$roaming\ocw\rides\old.fit", "$roaming\ocw\worlds\subscribed-rides.json"
    settings = "$homeDir\OCW\config\ocw.toml", "$roaming\ocw\secrets.toml", "$local\OCW\Logs\ocw-desktop.log"
    # Beside a downloaded world, OCW Studio's work.
    routes = "$homeDir\OCW\Routes\a.gpx", "$homeDir\OCW\Studio\autosave\a.json", "$roaming\ocw\workouts\w.toml", "$world\l.ocwpatch", "$world\routes\mine.ocwroute", "$world\patched\l.ocwpkg"
    worlds = "$world\l.ocwpkg", "$world\manifest.json", "$roaming\ocw\worlds\stream\ab\abcd"
    never = "$roaming\ocw\keys\world.key", "$homeDir\OCW\notes of mine.txt", "$world\exported.gpx"
}
function Make-Data {
    foreach ($d in $ours) { if (Test-Path -LiteralPath $d) { Remove-Item -Recurse -Force -LiteralPath $d } }
    foreach ($f in $sample.Values | ForEach-Object { $_ }) {
        New-Item -ItemType Directory -Force -Path (Split-Path $f) | Out-Null
        [IO.File]::WriteAllText($f, 'made up')
    }
    $sum = (Get-FileHash -Algorithm SHA256 -LiteralPath "$world\l.ocwpkg").Hash.ToLowerInvariant()
    [IO.File]::WriteAllText("$world\manifest.json", "{`"signed`": {`"files`": [{`"path`": `"l.ocwpkg`", `"size`": 7, `"sha256`": `"$sum`"}]}}")
}
function Left-Of { @($sample.Keys | Where-Object { @($sample[$_] | Where-Object { Test-Path -LiteralPath $_ }).Count -eq $sample[$_].Count }) }
function Gone-Of { @($sample.Keys | Where-Object { @($sample[$_] | Where-Object { Test-Path -LiteralPath $_ }).Count -eq 0 }) }

if ('data' -in $parts) {
    Write-Output 'data'
    Set-Aside
    try {
        foreach ($c in @(@('worlds', 'worlds'), @('none', ''), @('rides', 'rides'), @('settings', 'settings'), @('routes', 'routes'),
                @('rides,settings,routes,worlds', 'rides,settings,routes,worlds'))) {
            Make-Data
            $r = Start-Quiet $setup "--delete `"$($c[0])`" --upgrading `"`""
            $want = @($c[1] -split ',' | Where-Object { $_ })
            Same $r.Code 0 "OCWDELETE=$($c[0]) ends well"
            Same (Gone-Of) $want "OCWDELETE=$($c[0]) deletes just that"
            Same (Left-Of) @($sample.Keys | Where-Object { $_ -notin $want }) "  and keeps the rest"
        }
        Make-Data
        $r = Start-Quiet $setup '--delete "worlds,rides" --upgrading "{845139E5-1148-4CD4-AB06-D7854495624C}"'
        Same (Left-Of) @($sample.Keys) 'an upgrade deletes nothing'
        foreach ($bad in 'everything', 'worlds;rides', 'C:\', '..') {
            $r = Start-Quiet $setup "--delete `"$bad`" --upgrading `"`""
            Check ($r.Code -ne 0 -and @(Left-Of).Count -eq $sample.Count) "OCWDELETE=$bad deletes nothing"
        }
        # Junctions: the rides folder is one, and one lies inside the worlds.
        # (Over SSH Windows itself follows none that this account made; then
        # this shows only that they are seen and handled.)
        $else = Join-Path $Out 'elsewhere'
        New-Item -ItemType Directory -Force -Path $else | Out-Null
        [IO.File]::WriteAllText((Join-Path $else 'precious.fit'), 'precious')
        Remove-Item -Recurse -Force -LiteralPath "$homeDir\OCW\Activities"
        cmd /c mklink /J "$homeDir\OCW\Activities" $else | Out-Null
        cmd /c mklink /J "$roaming\ocw\worlds\stream\there" $else | Out-Null
        $r = Start-Quiet $setup '--delete "rides,worlds" --upgrading ""'
        Check ((Get-Content -LiteralPath (Join-Path $else 'precious.fit')) -eq 'precious') 'what junctions point to stays'
        Check (-not (Test-Path -LiteralPath "$roaming\ocw\worlds\stream")) 'a junction inside a deleted folder goes itself'
        Check ($r.Text -match 'is a link') 'and a folder that is one stays'
        # The environment has no say.
        Make-Data
        $r = Start-Quiet $setup '--delete "rides" --upgrading ""' 60 @{ USERPROFILE = $else; APPDATA = $else; LOCALAPPDATA = $else; HOME = $else; OCW_HOME = $else }
        Check (Test-Path -LiteralPath (Join-Path $else 'precious.fit')) 'environment variables do not move it elsewhere'
    } finally {
        if (Test-Path -LiteralPath "$homeDir\OCW\Activities") { cmd /c rmdir "$homeDir\OCW\Activities" 2>$null | Out-Null }
        Put-Back
        if (Test-Path -LiteralPath (Join-Path $Out 'elsewhere')) { Remove-Item -Recurse -Force -LiteralPath (Join-Path $Out 'elsewhere') }
    }
}

# ===== pages ================================================================
Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @'
using System; using System.Collections.Generic; using System.Drawing; using System.Runtime.InteropServices; using System.Text;
public static class OcwWin {
  delegate bool Proc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(Proc p, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr h, Proc p, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern int GetWindowLong(IntPtr h, int i);
  // The window's own style: IsWindowVisible is always false without a desktop.
  static bool IsShown(IntPtr h) { return (GetWindowLong(h, -16) & 0x10000000) != 0; }
  [DllImport("user32.dll")] static extern bool IsWindowEnabled(IntPtr h);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr SendMessageTimeout(IntPtr h, uint m, IntPtr w, StringBuilder s, uint f, uint ms, out IntPtr r);
  [DllImport("user32.dll")] static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
  [StructLayout(LayoutKind.Sequential)] struct R { public int L, T, Ri, B; }
  static string Text(IntPtr h) { var s = new StringBuilder(2048); IntPtr r; SendMessageTimeout(h, 0x0D, new IntPtr(2048), s, 2, 2000, out r); return s.ToString(); }
  static string Class(IntPtr h) { var s = new StringBuilder(256); GetClassName(h, s, 256); return s.ToString(); }
  // Visible windows of a process, biggest first.
  public static IntPtr[] Windows(int pid) {
    var l = new List<IntPtr>();
    EnumWindows((h, x) => { uint p; GetWindowThreadProcessId(h, out p); if (p == pid && IsShown(h)) l.Add(h); return true; }, IntPtr.Zero);
    l.Sort((a, b) => Area(b).CompareTo(Area(a)));
    return l.ToArray();
  }
  static long Area(IntPtr h) { R r; GetWindowRect(h, out r); return (long)(r.Ri - r.L) * (r.B - r.T); }
  // "class|enabled|text" of what a window shows.
  public static string[] Texts(IntPtr h) {
    var l = new List<string>(); l.Add("title|True|" + Text(h));
    EnumChildWindows(h, (c, x) => { if (IsShown(c)) l.Add(Class(c) + "|" + IsWindowEnabled(c) + "|" + Text(c)); return true; }, IntPtr.Zero);
    return l.ToArray();
  }
  public static bool Click(IntPtr h, string text) {
    bool done = false;
    EnumChildWindows(h, (c, x) => {
      if (!done && IsShown(c) && IsWindowEnabled(c) && Class(c).EndsWith("Button") && Text(c).Replace("&", "").StartsWith(text)) { PostMessage(c, 0xF5, IntPtr.Zero, IntPtr.Zero); done = true; }
      return true; }, IntPtr.Zero);
    return done;
  }
  // The window's own picture (never the screen). Returns how many colours a
  // coarse grid of it has: 1 is an empty picture.
  public static int Shot(IntPtr h, string file) {
    R r; GetWindowRect(h, out r);
    using (var b = new Bitmap(Math.Max(1, r.Ri - r.L), Math.Max(1, r.B - r.T))) {
      using (var g = Graphics.FromImage(b)) { var dc = g.GetHdc(); PrintWindow(h, dc, 2); g.ReleaseHdc(dc); }
      var c = new HashSet<int>();
      for (int y = 0; y < b.Height; y += 3) for (int x = 0; x < b.Width; x += 3) c.Add(b.GetPixel(x, y).ToArgb());
      b.Save(file, System.Drawing.Imaging.ImageFormat.Png);
      return c.Count;
    }
  }
}
'@
# Waits for a window of the process whose texts match.
function Wait-Page($p, [string]$pattern, [int]$limit = 60) {
    for ($i = 0; $i -lt $limit * 5; $i++) {
        if ($p.HasExited) { return $null }
        foreach ($h in [OcwWin]::Windows($p.Id)) { if (([OcwWin]::Texts($h) -join "`n") -match $pattern) { return $h } }
        Start-Sleep -Milliseconds 200
    }
    $null
}
function Show-Page($h, [string]$name) {
    Start-Sleep -Milliseconds 700
    $n = [OcwWin]::Shot($h, (Join-Path $Out "$name.png"))
    "          $name.png ($n colours)"
    [OcwWin]::Texts($h) | Where-Object { ($_ -split '\|', 3)[2] } | ForEach-Object { "          | $_" } | Set-Content -Encoding UTF8 (Join-Path $Out "$name.txt")
}

$de = (Get-UICulture).Name -like 'de*'
if ('pages' -in $parts -and -not [Environment]::UserInteractive) {
    # Windows Installer shows no page where there is no desktop.
    Write-Output 'pages'
    $script:notRun += "pages: no desktop in this session, Windows Installer shows none"
    Write-Output '  NOT RUN: no desktop in this session, Windows Installer shows no pages'
} elseif ('pages' -in $parts) {
    Write-Output 'pages'
    $w = if ($de) { @{ next = 'Weiter'; cancel = 'Abbrechen'; yes = 'Ja'; scope = 'Nur f'; ready = 'Bereit|Klicke auf Installieren'; features = 'Struktur'; uninstall = 'deinstallieren' } }
    else { @{ next = 'Next'; cancel = 'Cancel'; yes = 'Yes'; scope = 'Only for'; ready = 'Click Install'; features = 'icons in the tree'; uninstall = 'Uninstall' } }
    $log = Join-Path $Out 'pages.log'
    $p = Start-Process msiexec -PassThru -ArgumentList "/i `"$msi`" /l*v `"$log`""
    try {
        $steps = @(@('1-welcome', $w.next), @('2-for-whom', $w.scope), @('3-features', $w.features), @('4-ready', $w.ready))
        foreach ($s in $steps) {
            $h = Wait-Page $p $s[1] 90
            if (-not $h) { Check $false "page $($s[0])"; break }
            Check $true "page $($s[0])"
            Show-Page $h $s[0]
            if ($s[0] -eq '4-ready') { break }
            Check ([OcwWin]::Click($h, $w.next)) "  $($w.next)"
        }
        if ($h) {
            # Never the last click: nothing is installed here.
            [void][OcwWin]::Click($h, $w.cancel)
            $c = Wait-Page $p "\|$($w.yes)|\|&$($w.yes)" 20
            if ($c) { [void][OcwWin]::Click($c, $w.yes) }
            $c = Wait-Page $p '\|(&?Fertig|&?Finish)' 20
            if ($c) { Show-Page $c '5-cancelled'; [void][OcwWin]::Click($c, $(if ($de) { 'Fertig' } else { 'Finish' })) }
            Check ($p.WaitForExit(20000)) 'cancelled'
            Same $p.ExitCode 1602 'exit code of a cancelled installation'
        }
        $applied = Select-String -LiteralPath $log -Pattern '1031' | Select-Object -First 3 | ForEach-Object { "          $($_.Line.Trim())" }
        if ($de) { Check ([bool]$applied) 'Windows applied the German transform by itself' }
        $applied
    } finally { if (-not $p.HasExited) { $p.Kill() } }
}
if ('ask' -in $parts) {
    Write-Output 'ask'
    Set-Aside
    try {
        Make-Data
        $p = Start-Process $setup -PassThru -ArgumentList '--product {00000000-0000-0000-0000-000000000000}'
        try {
            $h = Wait-Page $p '(?m)Button\|True\|&?(Uninstall|Deinstallieren)$' 30
            Check ([bool]$h) 'the uninstall page'
            if (-not $h) { foreach ($x in [OcwWin]::Windows($p.Id)) { "          a window: $([OcwWin]::Texts($x) -join ' / ')" }; "          ended: $($p.HasExited)" }
            if ($h) {
                Show-Page $h '6-uninstall'
                [void][OcwWin]::Click($h, $(if ($de) { 'Fahrten' } else { 'Rides' }))
                Start-Sleep -Milliseconds 300
                [void][OcwWin]::Click($h, $(if ($de) { 'Deinstallieren' } else { 'Uninstall' }))
                $c = Wait-Page $p '\u2022' 10
                Check ([bool]$c) 'deleting rides is asked about once more'
                if ($c) { Show-Page $c '7-uninstall-sure'; [void][OcwWin]::Click($c, $(if ($de) { 'Nein' } else { 'No' })) }
                Start-Sleep -Milliseconds 500
                Check (-not $p.HasExited) 'No goes back to the page'
                [void][OcwWin]::Click($h, $(if ($de) { 'Abbrechen' } else { 'Cancel' }))
                Check ($p.WaitForExit(10000)) 'cancelled'
                Same (Left-Of) @($sample.Keys) 'nothing deleted'
            }
        } finally { if (-not $p.HasExited) { $p.Kill() } }
    } finally { Put-Back }
}

# ===== install ==============================================================
function Msi([string]$arguments, [string]$log) {
    $p = Start-Process msiexec -Wait -PassThru -ArgumentList "$arguments /qn /norestart /l*v `"$(Join-Path $Out $log)`""
    $p.ExitCode
}
if ('install' -in $parts) {
    Write-Output 'install'
    $key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\OpenCyclingWorld'
    $there = Join-Path $local 'Programs\Open Cycling World'
    $menu = Join-Path ([Environment]::GetFolderPath('Programs')) 'Open Cycling World.lnk'
    $menu2 = Join-Path ([Environment]::GetFolderPath('Programs')) 'OCW Studio.lnk'
    $desk = Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) 'Open Cycling World.lnk'
    if ((Test-Path $key) -or (Test-Path -LiteralPath $there)) { throw 'Open Cycling World is installed for this account: not touched' }
    Set-Aside
    try {
        Make-Data
        $files = @(Get-ChildItem -Recurse -File -LiteralPath $stage | ForEach-Object { $_.FullName.Substring($stage.Length + 1) })
        function Installed-Files { @(Get-ChildItem -Recurse -File -LiteralPath $there -ErrorAction SilentlyContinue | ForEach-Object { $_.FullName.Substring($there.Length + 1) } | Sort-Object) }
        $noServer = @($files + 'ocw-uninstall.exe' | Where-Object { $_ -ne 'ocw-server.exe' } | Sort-Object)

        $first = if ($older.Count) { $older[0] } else { $msi }
        $code = Msi "/i `"$first`"" 'install.log'
        if ($code -eq 1601) {
            $script:notRun += 'install: Windows Installer refuses this session (1601)'
            Write-Output '  NOT RUN: Windows Installer does not serve a non-administrator over SSH (error 1601, access denied)'
        } else {
            Same $code 0 'installs silently, per user'
            Same (Installed-Files) $noServer 'the files: everything but the server'
            Check ((Test-Path $menu) -and (Test-Path $menu2) -and (Test-Path $desk)) 'start menu and desktop'
            $e = Get-ItemProperty $key
            Same @($e.Publisher, $e.DisplayName) @('newk it GmbH', 'Open Cycling World') "Settings > Apps: $($e.DisplayVersion)"
            Same (Msi "/i `"$first`" ADDLOCAL=Server REMOVE=Studio" 'features.log') 0 'features changed'
            Check ((Test-Path "$there\ocw-server.exe") -and -not (Test-Path "$there\ocw-studio.exe") -and -not (Test-Path $menu2)) 'server on, Studio off'
            Remove-Item -Force -LiteralPath "$there\LICENSE-MIT"
            Same (Msi "/fa `"$first`"" 'repair.log') 0 'repair'
            Check (Test-Path "$there\LICENSE-MIT") 'a lost file is back'
            Same (Left-Of) @($sample.Keys) "the rider's data untouched"
            if ($older.Count) {
                $run = Start-Process (Join-Path $there 'ocw-server.exe') -PassThru -WindowStyle Hidden -ArgumentList '--bots 1 --seconds 600'
                Start-Sleep 2
                Same (Msi "/i `"$msi`"" 'upgrade.log') 0 'upgrade while the server runs'
                Check $run.HasExited 'the server was closed'
                $want = @($noServer + 'ocw-server.exe' | Where-Object { $_ -ne 'ocw-studio.exe' -and $_ -ne 'world-builder.exe' } | Sort-Object)
                Same (Installed-Files) $want 'the new files, the same features'
                foreach ($f in $want | Where-Object { $_ -ne 'ocw-uninstall.exe' }) {
                    if ((Get-FileHash "$there\$f").Hash -ne (Get-FileHash "$stage\$f").Hash) { Check $false "content of $f" }
                }
                Same (Left-Of) @($sample.Keys) 'an upgrade deletes no data'
                Same (Msi "/i `"$first`"" 'downgrade.log') 1603 'an older version refuses'
                Check (Test-Path "$there\ocw-desktop.exe") 'and changes nothing'
            }
            $r = Start-Quiet (Join-Path $there 'ocw-server.exe') '--bots 2 --seconds 3' 60 @{ OCW_AUDIO = 'off' }
            Same $r.Code 0 'the installed server runs'
            foreach ($c in @(@('', 'worlds'), @('OCWDELETE=none', ''), @('OCWDELETE=rides,settings,routes,worlds', 'rides,settings,routes,worlds'))) {
                if (-not (Test-Path $key)) { Same (Msi "/i `"$msi`" ADDLOCAL=Game" 'again.log') 0 'installed again' }
                Make-Data
                Same (Msi "/x `"$msi`" $($c[0])" 'uninstall.log') 0 "uninstall $($c[0])"
                Same (Gone-Of) @($c[1] -split ',' | Where-Object { $_ }) '  deletes just that'
                Check (-not (Test-Path $key) -and -not (Test-Path $there) -and -not (Test-Path $menu) -and -not (Test-Path $desk)) '  and leaves nothing installed'
            }
        }
    } finally { Put-Back }
}


# ===== allusers =============================================================
if ('allusers' -in $parts) {
    Write-Output 'allusers'
    $admin = (New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())).IsInRole('Administrators')
    $key = 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\OpenCyclingWorld'
    $there = Join-Path $env:ProgramFiles 'Open Cycling World'
    if (-not $admin -or -not $older.Count) {
        $script:notRun += 'allusers: needs an administrator and a second MSI (-TestVersion)'
        Write-Output '  NOT RUN: needs an administrator and a second MSI (-TestVersion)'
    } else {
        if ((Test-Path $key) -or (Test-Path -LiteralPath $there)) { throw 'Open Cycling World is installed for all users: not touched' }
        $every = 'ALLUSERS=1 MSIINSTALLPERUSER=""'
        Same (Msi "/i `"$($older[0])`" $every ADDLOCAL=Game,Server" 'all-install.log') 0 'installs for all users'
        Same (Msi "/i `"$msi`" $every" 'all-upgrade.log') 0 'upgrade for all users'
        Check ((Test-Path "$there\ocw-server.exe") -and -not (Test-Path "$there\ocw-studio.exe")) 'the same features'
        Check ((Get-ItemProperty $key).DisplayVersion -like "$((Split-Path $msi -Leaf).Split('-')[1]) *") 'the new version'
        Same (Msi "/x `"$msi`" OCWDELETE=none" 'all-uninstall.log') 0 'uninstall'
        Check (-not (Test-Path $key) -and -not (Test-Path -LiteralPath $there)) 'nothing left installed'
    }
}

Write-Output ''
foreach ($n in $script:notRun) { Write-Output "NOT RUN  $n" }
if ($script:failed) { Write-Output "$($script:failed) checks failed"; exit 1 }
Write-Output 'all checks that ran are fine'
