# Made with AI. Build the local Windows bundle without publishing or replacing an older build.
[CmdletBinding()]
param(
    [string]$Destination = (Join-Path $PSScriptRoot '..\dist'),
    [switch]$Offline
)

$ErrorActionPreference = 'Stop'
$destinationPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Destination)
Push-Location -LiteralPath (Split-Path -Parent $PSScriptRoot)
try {
    $options = @('--locked')
    if ($Offline) { $options += '--offline' }
    $metadata = cargo metadata --format-version 1 --no-deps @options
    if ($LASTEXITCODE -ne 0) { throw 'Could not read the Cargo workspace.' }
    $workspace = $metadata | ConvertFrom-Json
    $app = $workspace.packages | Where-Object { $_.name -eq 'garagekit' }
    $server = $workspace.packages | Where-Object { $_.name -eq 'garagekit-mcp' }
    if (!$app -or !$server -or $app.version -ne $server.version) {
        throw 'GarageKit and its MCP server need the same version for packaging.'
    }
    $name = "GarageKit-v$($app.version)-windows"
    $bundle = Join-Path $destinationPath $name
    $zip = Join-Path $destinationPath "$name.zip"
    $checksum = "$zip.sha256"
    if ((Test-Path -LiteralPath $bundle) -or (Test-Path -LiteralPath $zip) -or (Test-Path -LiteralPath $checksum)) {
        throw "A build of $name is already here. Choose another -Destination."
    }
    $docs = @('README.md', 'BETA-TESTING.md', 'MCP.md', 'LICENSE', 'MCP-SDK-LICENSE.txt', 'THIRD-PARTY-NOTICES.md')
    foreach ($doc in $docs) {
        if (!(Test-Path -LiteralPath $doc -PathType Leaf)) { throw "Missing $doc." }
    }
    foreach ($doc in 'README.md', 'BETA-TESTING.md', 'MCP.md') {
        if (!(Select-String -LiteralPath $doc -SimpleMatch 'Made with AI' -Quiet)) {
            throw "Missing Made with AI attribution in $doc."
        }
    }
    foreach ($doc in 'README.md', 'BETA-TESTING.md') {
        if (!(Select-String -LiteralPath $doc -SimpleMatch $app.version -Quiet)) {
            throw "Update the version in $doc to $($app.version) before packaging."
        }
    }

    # Even stripped executables contain file!() and panic locations from dependencies.
    # Pass paths with spaces as individual arguments and leave the caller's settings intact.
    $cargoHome = if ($env:CARGO_HOME) { [IO.Path]::GetFullPath($env:CARGO_HOME) } else { Join-Path $env:USERPROFILE '.cargo' }
    $roots = [ordered]@{
        home = $env:USERPROFILE
        cargo = $cargoHome
        garagekit = $workspace.workspace_root
        target = $workspace.target_directory
    }
    $previous = $env:CARGO_ENCODED_RUSTFLAGS
    $flags = @()
    if ($previous) { $flags += $previous }
    elseif ($env:RUSTFLAGS) { $flags += $env:RUSTFLAGS.Trim() -split '\s+' }
    $paths = foreach ($entry in $roots.GetEnumerator()) {
        $path = $entry.Value
        $flags += "--remap-path-prefix=$path=/$($entry.Key)"
        $path
        $path.Replace('\', '/')
    }
    try {
        $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
        cargo build --release -p garagekit -p garagekit-mcp @options
        if ($LASTEXITCODE -ne 0) { throw 'Windows build failed.' }
    } finally {
        $env:CARGO_ENCODED_RUSTFLAGS = $previous
    }
    $release = Join-Path $workspace.target_directory 'release'
    # A one-byte mapping also finds UTF-16 strings at odd byte offsets.
    $raw = [Text.Encoding]::GetEncoding(28591)
    foreach ($program in 'garagekit.exe', 'garagekit-mcp.exe') {
        $image = $raw.GetString([IO.File]::ReadAllBytes((Join-Path $release $program)))
        foreach ($path in $paths) {
            foreach ($encoding in [Text.Encoding]::UTF8, [Text.Encoding]::Unicode) {
                if ($image.Contains($raw.GetString($encoding.GetBytes($path)))) {
                    throw "$program still contains a local build path. Check the Rust compiler flags."
                }
            }
        }
    }
    $null = [System.IO.Directory]::CreateDirectory($bundle)
    Copy-Item -LiteralPath (Join-Path $release 'garagekit.exe') -Destination (Join-Path $bundle 'GarageKit.exe')
    Copy-Item -LiteralPath (Join-Path $release 'garagekit-mcp.exe') -Destination $bundle
    Copy-Item -LiteralPath $docs -Destination $bundle
    $version = & (Join-Path $bundle 'garagekit-mcp.exe') --version
    if ($LASTEXITCODE -ne 0 -or $version -ne "GarageKit MCP $($app.version)") {
        throw 'The bundled MCP server could not report its version.'
    }

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [System.IO.Compression.ZipFile]::CreateFromDirectory($bundle, $zip)
    $archive = [System.IO.Compression.ZipFile]::OpenRead($zip)
    try {
        $expected = $docs + @('GarageKit.exe', 'garagekit-mcp.exe')
        if ($archive.Entries.Count -ne $expected.Count) { throw 'Unexpected ZIP contents.' }
        foreach ($file in $expected) {
            $entry = $archive.GetEntry($file)
            if (!$entry) { throw "Missing $file in the ZIP." }
            $stream = $entry.Open()
            try {
                $archived = (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash
            } finally {
                $stream.Dispose()
            }
            $original = (Get-FileHash -LiteralPath (Join-Path $bundle $file) -Algorithm SHA256).Hash
            if ($archived -ne $original) { throw "ZIP contents differ for $file." }
        }
    } finally {
        $archive.Dispose()
    }
    $digest = Get-FileHash -LiteralPath $zip -Algorithm SHA256
    $output = [System.IO.File]::Open($checksum, [System.IO.FileMode]::CreateNew)
    try {
        $bytes = [System.Text.Encoding]::ASCII.GetBytes("$($digest.Hash.ToLowerInvariant())  $name.zip`n")
        $output.Write($bytes, 0, $bytes.Length)
    } finally {
        $output.Dispose()
    }
    $digest
} finally {
    Pop-Location
}
