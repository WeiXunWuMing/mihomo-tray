$ErrorActionPreference='Stop'
$root=Split-Path -Parent $PSScriptRoot
$dist=Join-Path $root 'zashboard\dist'
$source=Join-Path $PSScriptRoot 'panel-extension.js'
$target=Join-Path $dist 'mihomo-control.js'
if(!(Test-Path -LiteralPath (Join-Path $dist 'index.html'))){throw '找不到 Zashboard dist/index.html'}
Copy-Item -LiteralPath $source -Destination $target -Force
$index=Join-Path $dist 'index.html'
$html=[IO.File]::ReadAllText($index)
if($html -notmatch 'mihomo-control\.js'){
    $addition='    <script src="./mihomo-control.js"></script>'+[Environment]::NewLine+'  </body>'
    $html=$html.Replace('</body>',$addition)
    [IO.File]::WriteAllText($index,$html,(New-Object Text.UTF8Encoding($false)))
}
Write-Host 'Installed Mihomo control panel extension.'
