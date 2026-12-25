[CmdletBinding()]
param(
    [ValidateSet('Plan','PrepareSandbox','LocalProfileOnly','HostOffline','Guest')] [string]$Mode = 'Plan',
    [ValidateSet('debug','release')] [string]$Profile = 'debug',
    [string]$ExpectedSha256
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Assert-RegularPath([string]$Path) {
    $absolute = [IO.Path]::GetFullPath($Path)
    $probe = $absolute
    while ($probe) {
        # Stat without following a junction on the final component; check all ancestors.
        $entry = Get-Item -LiteralPath $probe -Force -ErrorAction Stop
        if (($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
            throw "Reparse path refused: $probe"
        }
        $parent = [IO.Directory]::GetParent($probe)
        if ($null -eq $parent) { break }
        $probe = $parent.FullName
    }
    return $absolute
}
function New-DisposableDirectory([string]$Parent, [string]$Leaf) {
    $null = Assert-RegularPath $Parent
    if ($Leaf -notmatch '^[a-zA-Z0-9.-]+$' -or $Leaf -in @('.', '..')) { throw 'Invalid child name.' }
    $p = Join-Path $Parent $Leaf
    if (Test-Path -LiteralPath $p) { throw "Not a fresh directory: $p" }
    $item = New-Item -Path $p -ItemType Directory -ErrorAction Stop
    return (Assert-RegularPath $item.FullName)
}
function Assert-Artifact([string]$File, [string]$Hash) {
    if ($Hash -notmatch '^[0-9A-Fa-f]{64}$') { throw 'Pass the SHA-256 from the verified local build.' }
    $null = Assert-RegularPath $File
    if (-not [IO.File]::Exists($File)) { throw 'PE file missing.' }
    $actual = (Get-FileHash -LiteralPath $File -Algorithm SHA256).Hash
    if ($actual -ne $Hash) { throw 'SHA-256 does not match build evidence.' }
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($File))
    try {
        if ($reader.ReadUInt16() -ne 0x5a4d) { throw 'Invalid DOS image.' }
        $reader.BaseStream.Position = 60
        $offset = $reader.ReadUInt32()
        if ($offset -lt 64 -or $offset -gt ($reader.BaseStream.Length - 6)) { throw 'Invalid PE offset.' }
        $reader.BaseStream.Position = $offset
        if ($reader.ReadUInt32() -ne 17744 -or $reader.ReadUInt16() -ne 0x8664) { throw 'Not an x64 PE.' }
    } finally { $reader.Dispose() }
    return $actual
}
function Get-ChildStartInfo([string]$Exe,[string]$ProfileRoot,[string]$Local,[string]$Roaming,[string]$Tmp) {
    $p = [Diagnostics.ProcessStartInfo]::new()
    $p.FileName = $Exe
    $p.WorkingDirectory = $ProfileRoot
    $p.UseShellExecute = $false
    $p.CreateNoWindow = $true
    $p.WindowStyle = [Diagnostics.ProcessWindowStyle]::Hidden
    $e = $p.EnvironmentVariables
    $e.Clear()
    foreach ($n in 'SystemRoot','WINDIR','SystemDrive','ComSpec','PROGRAMFILES','PROGRAMFILES(X86)','ProgramW6432','PROGRAMDATA','CommonProgramFiles','CommonProgramFiles(x86)','CommonProgramW6432','PROCESSOR_ARCHITECTURE','NUMBER_OF_PROCESSORS','USERNAME','USERDOMAIN','COMPUTERNAME','SESSIONNAME') {
        $v = [Environment]::GetEnvironmentVariable($n)
        if ($v) { $e[$n] = $v }
    }
    $sys = [Environment]::GetEnvironmentVariable('SystemRoot')
    if (-not $sys) { throw 'Windows system root unavailable.' }
    $e['PATH'] = (($sys + '\System32'),$sys,($sys + '\System32\Wbem') -join ';')
    $e['USERPROFILE'] = $ProfileRoot
    $e['HOMEDRIVE'] = [IO.Path]::GetPathRoot($ProfileRoot).TrimEnd('\')
    $e['HOMEPATH'] = $ProfileRoot.Substring($e['HOMEDRIVE'].Length)
    $e['LOCALAPPDATA'] = $Local
    $e['APPDATA'] = $Roaming
    $e['TMP'] = $Tmp
    $e['TEMP'] = $Tmp
    $e['WEBVIEW2_USER_DATA_FOLDER'] = Join-Path $Local 'app.otormund.vodkarebirth\webview'
    $e['WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS'] = '--force-renderer-accessibility --disable-background-networking --disable-component-update --disable-sync --no-pings --disable-domain-reliability --proxy-server=http://127.0.0.1:9 --proxy-bypass-list=localhost;*.localhost;127.0.0.1'
    return $p
}
function Test-Shell([Diagnostics.Process]$Process) {
    $Process.Refresh()
    if ($Process.HasExited -or $Process.MainWindowHandle -eq [IntPtr]::Zero) { return $false }
    $window = [Windows.Automation.AutomationElement]::FromHandle($Process.MainWindowHandle)
    if ($window.Current.ProcessId -ne $Process.Id) { return $false }
    foreach ($id in 'tab-Settings','tab-Saves') {
        $condition = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::AutomationIdProperty, $id)
        $control = $window.FindFirst([Windows.Automation.TreeScope]::Descendants, $condition)
        if ($null -eq $control) { return $false }
    }
    return $true
}
function Assert-NoPreviousInstance {
    if (@(Get-Process -Name 'vodka-rebirth-launcher' -ErrorAction SilentlyContinue).Count -gt 0) {
        throw 'Another Rebirth launcher is running; refusing single-instance forwarding.'
    }
}
function Save-NewJson([string]$File, $Value) {
    $json = $Value | ConvertTo-Json -Depth 8
    $f = [IO.File]::Open($File, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::Read)
    try {
        $b = [Text.UTF8Encoding]::new($false).GetBytes($json)
        $f.Write($b,0,$b.Length)
    } finally { $f.Dispose() }
}
function Get-SandboxConfig([string]$InputDirectory,[string]$OutputDirectory,[string]$Hash) {
    if ($Hash -notmatch '^[0-9A-Fa-f]{64}$') { throw 'Invalid SHA-256.' }
    $i = [Security.SecurityElement]::Escape((Assert-RegularPath $InputDirectory))
    $o = [Security.SecurityElement]::Escape((Assert-RegularPath $OutputDirectory))
    if ($i -eq $o) { throw 'Input must not be writable.' }
    return @"
<Configuration>
  <Networking>Disable</Networking><VGpu>Disable</VGpu><AudioInput>Disable</AudioInput><VideoInput>Disable</VideoInput><PrinterRedirection>Disable</PrinterRedirection><ClipboardRedirection>Disable</ClipboardRedirection>
  <MappedFolders>
    <MappedFolder><HostFolder>$i</HostFolder><SandboxFolder>C:\RebirthInput</SandboxFolder><ReadOnly>true</ReadOnly></MappedFolder>
    <MappedFolder><HostFolder>$o</HostFolder><SandboxFolder>C:\RebirthResults</SandboxFolder><ReadOnly>false</ReadOnly></MappedFolder>
  </MappedFolders>
  <LogonCommand><Command>powershell.exe -NoProfile -STA -File C:\RebirthInput\smoke-launcher.ps1 -Mode Guest -ExpectedSha256 $Hash</Command></LogonCommand>
</Configuration>
"@
}
function New-FakeLegacySave([string]$LocalRoot) {
    # Upstream v0.9.2 save_candidates() included LOCALAPPDATA\larp\data.
    # Its legacy slot parser accepts this nonempty synthetic blob and .display.
    $dir=Assert-RegularPath $LocalRoot
    foreach($part in 'larp','data','7952987A','saves','0009000000000001','00000000-0000-0000-0000-00007952987a','SARC0001'){
        $dir=New-DisposableDirectory $dir $part
    }
    [IO.File]::WriteAllText((Join-Path $dir 'save'),('rebirth-smoke-not-a-game-save-' + [guid]::NewGuid().ToString('N')))
    [IO.File]::WriteAllText((Join-Path $dir '.display'),'Synthetic earlier-port slot; not game data')
    return (Join-Path $LocalRoot 'larp\data\7952987A')
}
function Assert-LegacySaveNotAdopted([string]$Base,[string]$LegacyTitle,$ExpectedFingerprint) {
    $now=Get-LegacyRootDigest 'synthetic previous title save' $LegacyTitle 'save'
    if(($now | ConvertTo-Json -Compress) -cne ($ExpectedFingerprint | ConvertTo-Json -Compress)) {
        throw 'Fake previous-port save changed.'
    }
    # No real/fixture save files may exist in the new profile. A blank
    # generated title directory is okay, but any imported payload fails.
    $newTitle=Get-LegacyRootDigest 'disposable Rebirth title' (Join-Path $Base 'data\7952987A') 'save'
    if($newTitle.files -ne 0){throw 'Unexpected title data in isolated profile; previous-port save was not expected.'}
    $cfg=Join-Path $Base 'launcher-config.json'
    if(Test-Path -LiteralPath $cfg){
        $null=Assert-RegularPath $cfg
        $parsed=Get-Content -LiteralPath $cfg -Raw | ConvertFrom-Json
        if($parsed.paths.dataDir -ne (Join-Path $Base 'data')){throw 'Launcher configuration does not point to disposable Rebirth data.'}
    }
    return $true
}
. (Join-Path $PSScriptRoot 'smoke-observe.ps1')
if ($MyInvocation.InvocationName -eq '.') { return }
if ($env:OS -ne 'Windows_NT') { throw 'Requires Windows.' }
if ($Mode -eq 'Guest') {
    if ($env:USERNAME -ne 'WDAGUtilityAccount' -or $PSScriptRoot -ne 'C:\RebirthInput') {
        throw 'Guest mode must be run by the generated offline Windows Sandbox.'
    }
    Assert-OfflineAdapters
    $source = Join-Path $PSScriptRoot 'vodka-rebirth-launcher.exe'
} else {
    $repo = (Get-Item -LiteralPath (Join-Path $PSScriptRoot '..\..')).FullName
    $source = Join-Path $repo "launcher\src-tauri\target\$Profile\vodka-rebirth-launcher.exe"
}
$hash = Assert-Artifact $source $ExpectedSha256
if ($Mode -eq 'Plan') {
    [pscustomobject]@{mode='plan-only';profile=$Profile;sha256=$hash;source=$source;launched=$false}
    return
}
Assert-NoPreviousInstance
if ($Mode -eq 'HostOffline') { Assert-OfflineAdapters }
$root = New-DisposableDirectory ([IO.Path]::GetTempPath()) ('rebirth-smoke-' + [guid]::NewGuid().ToString('N'))
$inputDir = New-DisposableDirectory $root 'input'
$exe = Join-Path $inputDir 'vodka-rebirth-launcher.exe'
[IO.File]::Copy($source,$exe,$false)
$null = Assert-Artifact $exe $hash
if ($Mode -eq 'PrepareSandbox') {
    $outDir = New-DisposableDirectory $root 'results'
    [IO.File]::Copy($PSCommandPath,(Join-Path $inputDir 'smoke-launcher.ps1'),$false)
    [IO.File]::Copy((Join-Path $PSScriptRoot 'smoke-observe.ps1'),(Join-Path $inputDir 'smoke-observe.ps1'),$false)
    $wsb = Join-Path $root 'smoke.wsb'
    [IO.File]::WriteAllText($wsb,(Get-SandboxConfig $inputDir $outDir $hash),[Text.UTF8Encoding]::new($false))
    [pscustomobject]@{mode='prepared-only';wsb=$wsb;results=$outDir;sha256=$hash;launched=$false}
    return
}
$results = if ($Mode -eq 'Guest') { Assert-RegularPath 'C:\RebirthResults' } else { New-DisposableDirectory $root 'results' }
$reportFile = Join-Path $results 'result.json'
if (Test-Path -LiteralPath $reportFile) { throw 'Refusing to overwrite an earlier report.' }
$report = [ordered]@{version=1;mode=$Mode;sha256=$hash;status='failed';cycles=@();networkSamples=@();gameStartedByHarness=$false;networkOSIsolation=($Mode -eq 'Guest');offlineAdaptersChecked=($Mode -in @('Guest','HostOffline'));launcherRootObserved=$false;fakeSaveIntact=$false;fixtureKind='synthetic legacy SARC0001 under child LOCALAPPDATA\larp\data'}
try {
    if ($Mode -in @('LocalProfileOnly','HostOffline')) {
        $desk = [Environment]::GetFolderPath([Environment+SpecialFolder]::DesktopDirectory)
        $appLocal = [Environment]::GetFolderPath([Environment+SpecialFolder]::LocalApplicationData)
        $baseline = @(Get-PortFingerprint $desk $appLocal)
        $report.before = $baseline
    }
    Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
    $homeDir = New-DisposableDirectory $root 'user'
    $local = New-DisposableDirectory $homeDir 'local'
    $roaming = New-DisposableDirectory $homeDir 'roaming'
    $tmp = New-DisposableDirectory $homeDir 'tmp'
    $legacyTitle = New-FakeLegacySave $local
    $before = Get-LegacyRootDigest 'synthetic previous title save' $legacyTitle 'save'
    $base = Join-Path $local 'app.otormund.vodkarebirth'
    $startInfo = Get-ChildStartInfo $exe $homeDir $local $roaming $tmp
    foreach ($cycle in 1,2) {
        Assert-NoPreviousInstance
        if ($Mode -in @('Guest','HostOffline')) { Assert-OfflineAdapters }
        $child = [Diagnostics.Process]::Start($startInfo)
        try {
            $timer = [Diagnostics.Stopwatch]::StartNew()
            $ready = $false
            while ($timer.Elapsed.TotalSeconds -lt 45 -and -not $child.HasExited) {
                if ($Mode -in @('Guest','HostOffline')) { Assert-OfflineAdapters }
                try { $ready = Test-Shell $child } catch [Windows.Automation.ElementNotAvailableException] { $ready = $false }
                if ($ready) { break }
                Start-Sleep -Milliseconds 300
            }
            if (-not $ready) { throw "Cycle $cycle did not find both rendered shell tabs on the owned native window." }
            if ($Mode -in @('Guest','HostOffline')) { Assert-OfflineAdapters }
            $net = Read-OwnedTcpSample $child
            $report.networkSamples = @($report.networkSamples) + $net
            if ($net.available -and $net.establishedNonLoopback -gt 0) { throw "Cycle $cycle observed a non-loopback TCP connection in the sampled process tree." }
            if (-not $child.CloseMainWindow() -or -not $child.WaitForExit(12000)) { throw "Cycle $cycle did not exit normally." }
            if ($child.ExitCode -ne 0) { throw "Cycle $cycle launcher exit code $($child.ExitCode)." }
            if ($Mode -in @('Guest','HostOffline')) { Assert-OfflineAdapters }
            $report.cycles += [ordered]@{cycle=$cycle;shellControls=@('tab-Settings','tab-Saves');closedNormally=$true;exitCode=$child.ExitCode}
        } finally {
            if (-not $child.HasExited) { $child.Kill(); $null = $child.WaitForExit(10000) }
            $child.Dispose()
        }
    }
    $report.launcherRootObserved = Test-Path -LiteralPath (Join-Path $base 'webview') -PathType Container
    $report.fakeSaveIntact = Assert-LegacySaveNotAdopted $base $legacyTitle $before
    if (-not $report.launcherRootObserved -or -not $report.fakeSaveIntact -or (Test-Path -LiteralPath (Join-Path $base 'install\vodka.exe'))) { throw 'Unexpected smoke fixture state.' }
    if ($Mode -in @('Guest','HostOffline')) { Assert-OfflineAdapters }
    $report.status = 'passed'
} catch { $report.error = $_.Exception.Message; throw }
finally {
    $changed = $false
    if ($Mode -in @('Guest','HostOffline')) {
        try { Assert-OfflineAdapters } catch {
            $report.status='failed';$report.adapterError=$_.Exception.Message;$changed=$true
        }
    }
    if ($report.Contains('before')) {
        try {
            $report.after = @(Get-PortFingerprint $desk $appLocal)
            $report.legacyScopesUnchanged = (($report.before | ConvertTo-Json -Depth 4 -Compress) -ceq ($report.after | ConvertTo-Json -Depth 4 -Compress))
        } catch { $report.legacyScopesUnchanged=$null; $report.manifestError=$_.Exception.Message }
        if ($report.legacyScopesUnchanged -ne $true) { $report.status='failed';$changed=$true }
    }
    Save-NewJson $reportFile $report
    Write-Output "Evidence: $reportFile"
    if($changed) {throw 'Protected manifest or offline adapter check failed; inspect the evidence.'}
}
