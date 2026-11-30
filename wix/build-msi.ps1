# Construit target/release/Reliure-<version>.msi (éditeur : KOUAME).
# Prérequis (une fois) :
#   dotnet tool install --global wix --version 5.0.2
#   wix extension add -g WixToolset.UI.wixext/5.0.2
#   wix extension add -g WixToolset.Util.wixext/5.0.2
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

cargo build --release
if ($LASTEXITCODE -ne 0) { throw "échec de cargo build" }

$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$icon = Get-ChildItem target/release/build/img2comic-*/out/reliure.ico | Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (-not $icon) { throw "reliure.ico introuvable (build.rs)" }

# Contrat : wix/Licence.txt (UTF-8 ; « # » titre, « ## » section) -> RTF affiché par l'installeur.
function ConvertTo-Rtf([string]$s) {
    $sb = [System.Text.StringBuilder]::new()
    foreach ($c in $s.ToCharArray()) {
        if ($c -eq '\' -or $c -eq '{' -or $c -eq '}') { [void]$sb.Append('\').Append($c) }
        elseif ([int]$c -lt 128) { [void]$sb.Append($c) }
        else { [void]$sb.Append('\u').Append([int16][int]$c).Append('?') }
    }
    $sb.ToString()
}
$rtf = @('{\rtf1\ansi\ansicpg1252\deff0{\fonttbl{\f0\fswiss Segoe UI;}}\viewkind4\uc1\f0\fs18')
foreach ($line in Get-Content wix/Licence.txt -Encoding UTF8) {
    if ($line -match '^# (.*)') { $rtf += '\pard\qc\sa200\b\fs20 ' + (ConvertTo-Rtf $Matches[1]) + '\b0\fs18\par' }
    elseif ($line -match '^## (.*)') { $rtf += '\pard\sb120\sa60\b ' + (ConvertTo-Rtf $Matches[1]) + '\b0\par' }
    elseif ($line.Trim()) { $rtf += '\pard\sa120 ' + (ConvertTo-Rtf $line) + '\par' }
}
$rtf += '}'
$licence = Join-Path $root "target/release/Licence.rtf"
[System.IO.File]::WriteAllText($licence, ($rtf -join "`r`n"), [System.Text.Encoding]::ASCII)

$out = "target/release/Reliure-$version.msi"
wix build wix/Reliure.wxs -arch x64 -culture fr-FR -ext WixToolset.UI.wixext -ext WixToolset.Util.wixext `
    -d "Version=$version" -d "BinDir=target/release" -d "IconPath=$($icon.FullName)" -d "LicencePath=$licence" `
    -o $out
if ($LASTEXITCODE -ne 0) { throw "échec de wix build" }
# Empreinte à publier avec le MSI (vérifiée par la mise à jour intégrée).
$hash = (Get-FileHash $out -Algorithm SHA256).Hash.ToLower()
[System.IO.File]::WriteAllText((Join-Path $root "$out.sha256"), "$hash  Reliure-$version.msi`n")
Write-Host "MSI : $out (+ .sha256)"
