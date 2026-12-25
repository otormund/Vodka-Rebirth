# Read-only smoke observations. No settings are changed and no endpoints are logged.
function Get-LegacyRootDigest([string]$Tag,[string]$Path,[string]$Kind) {
    # Avoid following reparse points, including a linked ancestor of a missing leaf.
    $ancestor=$Path
    while (-not (Test-Path -LiteralPath $ancestor)) {
        $parent=[IO.Directory]::GetParent($ancestor)
        if ($null -eq $parent) { throw 'Cannot verify legacy root.' }
        $ancestor=$parent.FullName
    }
    $null=Assert-RegularPath $ancestor
    if (-not (Test-Path -LiteralPath $Path)) {
        return [pscustomobject][ordered]@{scope=$Tag;exists=$false;files=0;contentHashed=0;metadataOnly=0;digest=$null}
    }
    $rootItem=Get-Item -LiteralPath $Path -Force
    if($Kind -eq 'presence') {
        return [pscustomobject][ordered]@{scope=$Tag;exists=$true;files=0;contentHashed=0;metadataOnly=1;digest=('directory-mtime-utc:'+ $rootItem.LastWriteTimeUtc.Ticks)}
    }
    $rootName=$rootItem.FullName.TrimEnd('\')
    $queue=[Collections.Generic.Stack[IO.FileSystemInfo]]::new()
    $queue.Push($rootItem)
    $lines=[Collections.Generic.List[string]]::new()
    $files=0;$hashed=0;$bytes=[long]0
    while ($queue.Count -gt 0) {
        $entry=$queue.Pop()
        $rel=$entry.FullName.Substring($rootName.Length)
        if (($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {throw "Refusing linked entry in $Tag."}
        if ($entry -is [IO.DirectoryInfo]) {
            $lines.Add('d|'+$rel)
            foreach ($childEntry in $entry.EnumerateFileSystemInfos()) {
                if($entry.FullName -eq $rootItem.FullName -and $Kind -eq 'topConfig'){
                    if($childEntry -is [IO.DirectoryInfo] -or $childEntry.Name -notmatch '(?i)(\.ini$|\.toml$|^launcher-config\.json$|^\.vise-install-manifest\.json$)'){continue}
                }
                $queue.Push($childEntry)
            }
        } else {
            $files++
            $signature='meta'
            # Media are identified by path/length/mtime; do not read media payloads.
            $hashContent=($entry.Length -le 32MB -and ($Kind -in @('save','topConfig','file') -or $entry.Extension -match '^(?i:\.dll|\.asi|\.off|\.disabled|\.luau|\.lua|\.ps1|\.ini|\.toml|\.json|\.js|\.css|\.html|\.txt)$'))
            if($hashContent) {
                $bytes+=$entry.Length
                if($bytes -gt 384MB){throw "Read budget exceeded in $Tag."}
                $signature=(Get-FileHash -LiteralPath $entry.FullName -Algorithm SHA256).Hash;$hashed++
            }
            $lines.Add(('f|{0}|{1}|{2}|{3}' -f $rel,$entry.Length,$entry.LastWriteTimeUtc.Ticks,$signature))
        }
        if (($files + $queue.Count) -gt 8192 -or $lines.Count -gt 8192) {throw "Entry budget exceeded in $Tag."}
    }
    $lines.Sort([StringComparer]::Ordinal)
    $encoded=[Text.Encoding]::UTF8.GetBytes([string]::Join([char]10,$lines))
    $hashAlgo=[Security.Cryptography.SHA256]::Create()
    try {$digest=[BitConverter]::ToString($hashAlgo.ComputeHash($encoded)).Replace('-','')}finally{$hashAlgo.Dispose()}
    return [pscustomobject][ordered]@{scope=$Tag;exists=$true;files=$files;contentHashed=$hashed;metadataOnly=($files-$hashed);digest=$digest}
}
function Get-PortFingerprint([string]$Desktop,[string]$AppLocal) {
    $vodka=Join-Path $Desktop 'VODKA';$lmb=Join-Path $Desktop 'LarpMoreBetter-0.8.1'
    Get-LegacyRootDigest 'VODKA top-level settings' $vodka 'topConfig'
    foreach ($n in 'mods','plugins','scripts','profiles'){Get-LegacyRootDigest "VODKA $n" (Join-Path $vodka $n) 'mods'}
    Get-LegacyRootDigest 'VODKA portable title saves' (Join-Path $vodka 'data\7952987A') 'save'
    Get-LegacyRootDigest 'LARP default title saves' (Join-Path $AppLocal 'larp\data\7952987A') 'save'
    Get-LegacyRootDigest 'LARP default bindings' (Join-Path $AppLocal 'larp\data\bindings.ini') 'file'
    Get-LegacyRootDigest 'LARP launcher config' (Join-Path $AppLocal 'larp-launcher\launcher-config.json') 'file'
    Get-LegacyRootDigest 'LMB known settings' (Join-Path $lmb 'lmb.toml') 'file'
    Get-LegacyRootDigest 'LMB known title saves' (Join-Path $lmb 'data\7952987A') 'save'
    Get-LegacyRootDigest 'Rebirth real LOCALAPPDATA profile directory' (Join-Path $AppLocal 'app.otormund.vodkarebirth') 'presence'
    Get-LegacyRootDigest 'Rebirth real WebView directory' (Join-Path $AppLocal 'app.otormund.vodkarebirth\webview') 'presence'
    Get-LegacyRootDigest 'Rebirth real window settings' (Join-Path $AppLocal 'app.otormund.vodkarebirth\launcher-window.json') 'file'
    Get-LegacyRootDigest 'Rebirth real config' (Join-Path $AppLocal 'app.otormund.vodkarebirth\launcher-config.json') 'file'
}
function Assert-OfflineAdapters([object[]]$Adapters = [Net.NetworkInformation.NetworkInterface]::GetAllNetworkInterfaces()) {
    if ($null -eq $Adapters -or $Adapters.Count -eq 0) { throw 'Network adapter status could not be verified.' }
    $connected = @($Adapters | Where-Object {
        $_.OperationalStatus -eq 'Up' -and $_.NetworkInterfaceType -ne 'Loopback'
    })
    if ($connected.Count) { throw 'Offline smoke refused: a non-loopback network adapter is Up. Disconnect manually before running.' }
}
function Read-OwnedTcpSample([Diagnostics.Process]$Process) {
    # One post-bootstrap snapshot, not a network firewall, traffic capture or process audit.
    # Starting times rule out stale child links whose parent PID was reused.
    $coverage='launcher-and-discovered-webviews'
    $owned=[Collections.Generic.List[object]]::new()
    $birth=$Process.StartTime.ToUniversalTime()
    $owned.Add([pscustomobject]@{pid=$Process.Id;parent=$null;image='vodka-rebirth-launcher.exe';created=$birth})
    try {
        for($i=0;$i -lt $owned.Count;$i++) {
            if($owned.Count -gt 32){throw 'descendant limit'}
            $pp=$owned[$i]
            foreach($c in @(Get-CimInstance -ClassName Win32_Process -Filter "ParentProcessId=$($pp.pid) AND Name='msedgewebview2.exe'" -OperationTimeoutSec 3 -ErrorAction Stop)){
                if($c.CreationDate -isnot [datetime] -or $c.CreationDate.ToUniversalTime() -lt $pp.created){continue}
                if(-not @($owned | Where-Object {$_.pid -eq [int]$c.ProcessId}).Count){
                    $owned.Add([pscustomobject]@{pid=[int]$c.ProcessId;parent=$pp.pid;image='msedgewebview2.exe';created=$c.CreationDate.ToUniversalTime()})
                }
            }
        }
    } catch { $coverage='launcher-only';$launch=$owned[0];$owned.Clear();$owned.Add($launch) }
    $nonlocal=0;$local=0;$attribution=@()
    try {
        foreach($candidate in $owned){
            $live=Get-Process -Id $candidate.pid -ErrorAction SilentlyContinue
            if(-not $live){continue}
            # CIM truncates timestamp precision; allow only a tiny fractional tolerance.
            if([Math]::Abs(($live.StartTime.ToUniversalTime()-$candidate.created).TotalMilliseconds) -gt 2){continue}
            if($candidate.pid -ne $Process.Id -and $live.ProcessName -ne 'msedgewebview2'){continue}
            $loops=0;$remote=0
            try {$connections=@(Get-NetTCPConnection -OwningProcess $candidate.pid -State Established -ErrorAction Stop)} catch {
                if($_.FullyQualifiedErrorId -like '*CmdletizationQuery_NotFound*') {$connections=@()}else{throw}
            }
            foreach($c in $connections){
                $address=[Net.IPAddress]::Parse([string]$c.RemoteAddress)
                if($address.IsIPv4MappedToIPv6){$address=$address.MapToIPv4()}
                if([Net.IPAddress]::IsLoopback($address)){$local++;$loops++}else{$nonlocal++;$remote++}
            }
            $attribution+= [pscustomobject]@{pid=$candidate.pid;parent=$candidate.parent;image=$candidate.image;establishedLoopback=$loops;establishedNonLoopback=$remote}
        }
        if(-not @($attribution | Where-Object {$_.pid -eq $Process.Id}).Count){throw 'Original launcher unavailable'}
        return [pscustomobject]@{available=$true;coverage=$coverage;pidsSampled=$attribution.Count;establishedLoopback=$local;establishedNonLoopback=$nonlocal;attribution=$attribution}
    } catch {
        return [pscustomobject]@{available=$false;coverage=$coverage;pidsSampled=$null;establishedLoopback=$null;establishedNonLoopback=$null;attribution=@()}
    }
}
