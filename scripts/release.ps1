param(
    [string]$Workspace = (Join-Path $env:LOCALAPPDATA 'MihomoStandalonePublisher\Builds'),
    [string]$Notes,
    [string]$Version,
    [switch]$Publish,
    [switch]$SignRulesOnly
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$base = Join-Path $Workspace 'Archive\Mihomo-Standalone-R9-Windows-x64.zip'
if ((Get-FileHash -LiteralPath $base).Hash -ne 'F6E58DEAEA21E603A545BDD5B35FE25881C3E0FE8FFA30B761FA041AB5EF33E6') { throw 'Unexpected base archive' }
$previous = '-'
$releases = Join-Path $Workspace 'Releases'
$prior = Get-ChildItem -LiteralPath $releases -Directory -Filter 'v*' | Where-Object Name -Match '^v\d+\.\d+\.\d+$' | Sort-Object {[version]$_.Name.Substring(1)} -Descending | Select-Object -First 1
if ($prior) {
    $last=[version]$prior.Name.Substring(1)
    if (!$Version) {$Version='{0}.{1}.{2}' -f $last.Major,$last.Minor,($last.Build+1)}
    $previous = Join-Path $prior.FullName 'manifest.json'
} else {
    $last=[version]'0.0.0'
    if (!$Version) {$Version='0.1.0'}
    $previous = Join-Path $releases 'R19\manifest.json'
}
if ($Version -notmatch '^\d+\.\d+\.\d+$' -or [version]$Version -le $last) {throw 'Expected a higher major.minor.patch version'}
$tag = "v$Version"
$build = Join-Path $Workspace ('Build-' + [guid]::NewGuid().ToString('N'))
$stage = Join-Path $build 'Windows'
$out = Join-Path $build $tag
function Remove-Build {
    if ((Resolve-Path -LiteralPath $build).Path -eq $build -and (Split-Path $build -Leaf) -match '^Build-[a-f0-9]{32}$' -and (Split-Path $build -Parent) -eq $Workspace) {
        Remove-Item -LiteralPath $build -Recurse -Force
    }
}
$null = New-Item -ItemType Directory -Path $out
Add-Type -AssemblyName System.Security
Add-Type -AssemblyName System.IO.Compression.FileSystem
Add-Type -AssemblyName System.IO.Compression
[IO.Compression.ZipFile]::ExtractToDirectory($base, $stage)
$node = Join-Path $stage 'tools\node.exe'
$env:NODE_PATH = Join-Path $stage 'tools\node_modules'
$sealed = [IO.File]::ReadAllBytes((Join-Path $env:LOCALAPPDATA 'MihomoStandalonePublisher\publisher.dpapi'))
$signing = [Security.Cryptography.ProtectedData]::Unprotect($sealed,$null,'CurrentUser')
try {
    if ($SignRulesOnly) {
        [Convert]::ToBase64String($signing) | & $node "$PSScriptRoot\build.cjs" --sign-rules
    } else {
        [Convert]::ToBase64String($signing) | & $node "$PSScriptRoot\build.cjs" $stage $out $previous $Notes
    }
    if ($LASTEXITCODE) { throw 'Build failed' }
} finally { [Array]::Clear($signing,0,$signing.Length) }
if ($SignRulesOnly) { Remove-Build; return }
function Write-Distribution([string]$Name,[string[]]$Names) {
    $zip = [IO.Compression.ZipFile]::Open((Join-Path $out $Name),[IO.Compression.ZipArchiveMode]::Create,[Text.Encoding]::UTF8)
    try {
        foreach ($entry in $Names) {
            $file = Join-Path $stage $entry
            $null = [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip,$file,$entry.Replace('\','/'),[IO.Compression.CompressionLevel]::Optimal)
        }
    } finally { $zip.Dispose() }
}
$kit = "Mihomo-Standalone-$Version-Windows-x64"
$files = Get-ChildItem -LiteralPath $stage -Recurse -File -Force | ForEach-Object { $_.FullName.Substring($stage.Length+1) }
Write-Distribution "$kit.zip" $files
$hashes = Get-ChildItem -LiteralPath $out -File | ForEach-Object { (Get-FileHash -LiteralPath $_.FullName).Hash.ToLowerInvariant() + '  ' + $_.Name }
[IO.File]::WriteAllLines("$out\SHA256SUMS.txt",[string[]]$hashes,[Text.Encoding]::ASCII)
foreach ($test in 'check','stats-check','control-check','subscription-check','port-check','update-check') {
    Copy-Item -LiteralPath "$repo\Windows\tools\$test.cjs" -Destination "$stage\tools"
    & $node "$stage\tools\$test.cjs"
    if ($LASTEXITCODE) { throw "Test failed $test" }
}
& $node "$PSScriptRoot\windows-check.cjs" $stage
if ($LASTEXITCODE) { throw 'Windows integration test failed' }
if (Test-Path -LiteralPath "$out\app.gz") {
    Push-Location -LiteralPath $stage
    try {
        foreach ($case in '1:','timeout:',':','timeout:other',':off') {
            $env:TEST_ROLLBACK,$env:TEST_PROXY=$case.Split(':')
            & $node "$PSScriptRoot\handoff-check.cjs" $out
            if ($LASTEXITCODE) {throw 'Control restart test failed'}
        }
    } finally {Pop-Location}
}
if ((Resolve-Path -LiteralPath $out).Path -ne "$build\$tag" -or (Test-Path -LiteralPath "$releases\$tag")) {throw 'Unexpected release folder'}
Move-Item -LiteralPath $out -Destination $releases
if ($Publish) {
    & $node "$PSScriptRoot\publish.cjs" "$releases\$tag"
    if ($LASTEXITCODE) { throw 'Publish failed' }
}
Write-Output "Verified $releases\$tag"
Remove-Build
