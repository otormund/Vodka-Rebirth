#requires -Version 7.2
<#
.SYNOPSIS
Mirror a published otormund/Vodka-Rebirth release to https://git.gtahub.st/tormund/Vodka-Rebirth.
.DESCRIPTION
Run from the public repository with a local main and the matching tag.
Use a directory containing the six signed release assets and optionally
Vodka-Rebirth-Installer.zip. Supply GTAHUB_TOKEN or -TokenFile for publishing.
Existing attachments are never overwritten. -CheckAssets works offline.
.EXAMPLE
pwsh scripts/publish-mirror.ps1 -Tag v0.0.2 -Dist dist -CheckAssets
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidatePattern('^v[0-9]+\.[0-9]+\.[0-9]+$')][string]$Tag,
    [string]$Dist = (Join-Path (Split-Path -Parent $PSScriptRoot) 'dist'),
    [string]$TokenFile = '',
    [switch]$CheckAssets
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$source = 'otormund/Vodka-Rebirth'
$mirror = 'tormund/Vodka-Rebirth'
$api = "https://git.gtahub.st/api/v1/repos/$mirror"
$Dist = (Resolve-Path -LiteralPath $Dist).Path

# Keep the inherited packaging fixtures available only for offline checks.
if ($CheckAssets -and (Test-Path -LiteralPath "$Dist/SHA256SUMS.txt") -and
    !(Test-Path -LiteralPath "$Dist/rebirth-update.json")) {
    $sums = Join-Path $Dist 'SHA256SUMS.txt'
    $lines = @(Get-Content -LiteralPath $sums)
    $assets = @()
    foreach ($name in 'vodka-win64.zip', 'VODKA-Setup.exe', 'vodka-linux-x86_64.tar.gz') {
        $escaped = [regex]::Escape($name)
        $entries = @($lines -cmatch "(^|[ \t])\*?$escaped[ \t]*$")
        if ($entries.Count -eq 0 -and $name -ne 'vodka-win64.zip') { continue }
        if ($entries.Count -ne 1 -or $entries[0] -cnotmatch "^([0-9a-fA-F]{64})[ \t]+\*?$escaped[ \t]*$") {
            throw "Expected one SHA256SUMS.txt entry for $name."
        }
        $expected = $Matches[1]
        $path = Join-Path $Dist $name
        if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { throw "Missing $path" }
        if ((Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $expected) {
            throw "SHA256SUMS.txt does not match $name."
        }
        $assets += $path
    }
    $assets += $sums
    if ($CheckAssets) {
        $assets | ForEach-Object { Split-Path -Leaf $_ }
        return
    }
}

$names = @('rebirth-bootstrap.json','rebirth-bootstrap.sig','vodka-rebirth-bootstrap.exe',
    'rebirth-update.json','rebirth-update.sig','vodka-rebirth-win64.zip')
$installer = 'Vodka-Rebirth-Installer.zip'
$hashes = @{}
foreach ($name in $names) {
    $hashes[$name] = (Get-FileHash -LiteralPath "$Dist/$name" -Algorithm SHA256).Hash
}
$pin = Join-Path $root 'launcher/src-tauri/src/updater/update-public-key.hex'
$verify = @"
const fs=require('node:fs'),crypto=require('node:crypto'),path=require('node:path');
const [dir,pin,tag,repo]=process.argv.slice(2);
const read=name=>fs.readFileSync(path.join(dir,name));
const hex=fs.readFileSync(pin,'utf8').trim();
if(!/^[a-f0-9]{64}$/i.test(hex)) throw Error('Missing release public key');
const key=crypto.createPublicKey({key:Buffer.from('302a300506032b6570032100'+hex,'hex'),format:'der',type:'spki'});
let build;
for(const [stem,field,name] of [['rebirth-bootstrap','helper','vodka-rebirth-bootstrap.exe'],['rebirth-update','archive','vodka-rebirth-win64.zip']]){
    const raw=read(stem+'.json');
    if(!crypto.verify(null,raw,key,read(stem+'.sig'))) throw Error('Invalid signature: '+stem);
    const m=JSON.parse(raw),asset=m[field],bytes=read(name);
    if(m.repository!==repo || m.tag!==tag || !m.build_id || (build && build!==m.build_id)) throw Error('Wrong release: '+stem);
    if(asset.path!==name || asset.size!==bytes.length || asset.sha256!==crypto.createHash('sha256').update(bytes).digest('hex')) throw Error('Invalid asset: '+name);
    build=m.build_id;
}
console.log(build);
"@
$build = $verify | & node - $Dist $pin $Tag $source
if ($LASTEXITCODE -ne 0 -or !$build) { throw 'Signed release verification failed.' }
if (Test-Path -LiteralPath "$Dist/$installer") {
    $zip = [IO.Compression.ZipFile]::OpenRead("$Dist/$installer")
    try {
        if ($zip.Entries.Count -ne 3) { throw 'Unexpected installer inventory.' }
        foreach ($name in $names[0..2]) {
            $entry = $zip.GetEntry($name)
            if (!$entry) { throw "Installer missing $name" }
            $stream = $entry.Open()
            try {
                if ((Get-FileHash -InputStream $stream -Algorithm SHA256).Hash -ne $hashes[$name]) { throw "Installer mismatch: $name" }
            } finally { $stream.Dispose() }
        }
    } finally { $zip.Dispose() }
    $names += $installer
    $hashes[$installer] = (Get-FileHash -LiteralPath "$Dist/$installer").Hash
}
if ($CheckAssets) { $names; return }

$commit = git -C $root rev-parse --verify "refs/tags/$Tag^{commit}"
if ($LASTEXITCODE -ne 0 -or !$commit -or !$build.StartsWith($commit.Substring(0,12)+'-')) { throw 'Tag does not match signed build.' }
git -C $root merge-base --is-ancestor $commit refs/heads/main
if ($LASTEXITCODE -ne 0) { throw 'Public main must contain the release commit.' }
$gh = Invoke-RestMethod "https://api.github.com/repos/$source/releases/tags/$Tag"
if ($gh.tag_name -cne $Tag -or $gh.draft -or $gh.prerelease) { throw 'Expected a published stable GitHub release.' }
if ($gh.assets.name -ccontains $installer -and $names -cnotcontains $installer) { throw "Add $installer to Dist." }
foreach ($name in $names) {
    $asset = @($gh.assets | Where-Object name -CEQ $name)
    if ($asset.Count -ne 1 -or $asset[0].digest -ne "sha256:$($hashes[$name])") { throw "Missing or mismatched GitHub digest for $name" }
}
$token = if ($TokenFile) { (Get-Content -LiteralPath $TokenFile -Raw).Trim() } else { $env:GTAHUB_TOKEN }
if (!$token) { throw 'Supply GTAHUB_TOKEN or -TokenFile.' }
$headers = @{Authorization="token $token"}
$release = $null
try { $release = Invoke-RestMethod -Headers $headers "$api/releases/tags/$Tag" }
catch { if ($_.Exception.Response.StatusCode -ne 404) { throw } }
if ($release -and ($release.tag_name -cne $Tag -or $release.draft -or $release.prerelease)) { throw 'Unexpected mirror release.' }
$previous = $env:REBIRTH_MIRROR_HEADER
try {
    $env:REBIRTH_MIRROR_HEADER = "Authorization: token $token"
    git -C $root --config-env=http.extraHeader=REBIRTH_MIRROR_HEADER push "https://git.gtahub.st/$mirror.git" 'refs/heads/main:refs/heads/main' "refs/tags/$Tag:refs/tags/$Tag"
    if ($LASTEXITCODE -ne 0) { throw 'Mirror push failed.' }
} finally { $env:REBIRTH_MIRROR_HEADER = $previous }
if (!$release) {
    $payload = @{tag_name=$Tag;name=($gh.name ?? $Tag);body=[string]$gh.body;draft=$false;prerelease=$false} | ConvertTo-Json
    $release = Invoke-RestMethod -Method Post -Headers $headers -ContentType 'application/json; charset=utf-8' -Body $payload "$api/releases"
}
foreach ($name in $names) {
    if ($release.assets.name -contains $name) { Write-Warning "Existing attachment preserved without verification: $name"; continue }
    $file = Get-Item -LiteralPath "$Dist/$name"
    if ((Get-FileHash -LiteralPath $file.FullName).Hash -ne $hashes[$name]) { throw "Changed file: $name" }
    Invoke-RestMethod -Method Post -Headers $headers -Form @{attachment=$file} "$api/releases/$($release.id)/assets?name=$name" | Out-Null
}
"https://git.gtahub.st/$mirror/releases/tag/$Tag"
