param(
    [Parameter(Mandatory)][string]$Binary,
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][ValidateSet('arm64', 'x64')][string]$Architecture,
    [Parameter(Mandatory)][string]$Destination
)
$ErrorActionPreference = 'Stop'

if ($Version -cnotmatch '\A[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?\z') {
    throw 'Expected a Cargo package version'
}
if ($env:GITHUB_REF_TYPE -eq 'tag' -and $env:GITHUB_REF_NAME -cne 'nightly' -and $env:GITHUB_REF_NAME -cne "v$Version") {
    throw "Release tag must match Cargo/release version v$Version (got $($env:GITHUB_REF_NAME))"
}

$Binary = (Resolve-Path -LiteralPath $Binary).Path
$machine = @{ arm64 = 0xaa64; x64 = 0x8664 }[$Architecture]
$pe = [System.IO.File]::ReadAllBytes($Binary)
if ($pe.Length -lt 64 -or [BitConverter]::ToUInt16($pe, 0) -ne 0x5a4d) {
    throw 'Expected a Windows PE executable'
}
$offset = [BitConverter]::ToInt32($pe, 0x3c)
if ($offset -lt 0 -or $offset -gt $pe.Length - 6 -or
    [BitConverter]::ToUInt32($pe, $offset) -ne 0x4550 -or
    [BitConverter]::ToUInt16($pe, $offset + 4) -ne $machine) {
    throw "Expected a Windows $Architecture executable"
}
# Windows does not come with this DLL, so the app would not start everywhere.
if ([Text.Encoding]::ASCII.GetString($pe).Contains('VCRUNTIME140.dll')) {
    throw 'Expected a statically linked C runtime (see .cargo/config.toml)'
}

$Destination = (New-Item -Path $Destination -ItemType Directory -Force).FullName
$filename = "shoutkit-v$Version-windows-$Architecture.zip"
$archive = Join-Path $Destination $filename
$stage = Join-Path ([IO.Path]::GetTempPath()) ([Guid]::NewGuid().ToString())
$root = Join-Path $stage 'ShoutKit'
try {
    New-Item -Path $root -ItemType Directory -Force | Out-Null
    Copy-Item -LiteralPath $Binary -Destination (Join-Path $root 'shoutkit.exe')
    Copy-Item -LiteralPath LICENSE,assets/LICENSE-LUCIDE,assets/LICENSE-APACHE,assets/LICENSES-THIRD-PARTY.txt -Destination $root
    Copy-Item -LiteralPath packaging/native/windows.txt -Destination (Join-Path $root 'START-HERE.txt')
    Compress-Archive -LiteralPath $root -DestinationPath $archive -Force

    Expand-Archive -LiteralPath $archive -DestinationPath (Join-Path $stage 'check')
    $extracted = Join-Path $stage 'check/ShoutKit'
    foreach ($file in @('shoutkit.exe', 'LICENSE', 'LICENSE-LUCIDE', 'LICENSE-APACHE', 'LICENSES-THIRD-PARTY.txt', 'START-HERE.txt')) {
        if ((Get-FileHash -LiteralPath (Join-Path $root $file)).Hash -ne
            (Get-FileHash -LiteralPath (Join-Path $extracted $file)).Hash) {
            throw "Archive did not preserve $file"
        }
    }
    $digest = (Get-FileHash -Algorithm SHA256 -LiteralPath $archive).Hash.ToLowerInvariant()
    [IO.File]::WriteAllText("$archive.sha256", "$digest  $filename`n", [Text.Encoding]::ASCII)
}
finally {
    if (Test-Path -LiteralPath $stage) {
        Remove-Item -LiteralPath $stage -Recurse -Force
    }
}
