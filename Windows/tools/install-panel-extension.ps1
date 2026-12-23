$ErrorActionPreference='Stop'
$root=Split-Path -Parent $PSScriptRoot
$dist=Join-Path $root 'zashboard\dist'
$source=Join-Path $PSScriptRoot 'panel-extension.js'
$target=Join-Path $dist 'mihomo-control.js'
if(!(Test-Path -LiteralPath (Join-Path $dist 'index.html'))){throw 'Missing Zashboard dist/index.html'}
Copy-Item -LiteralPath $source -Destination $target -Force
$index=Join-Path $dist 'index.html'
$html=[IO.File]::ReadAllText($index)
$version=(Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash.Substring(0,12)
$tag='<script src="./mihomo-control.js?v='+$version+'"></script>'
$without=[regex]::Replace($html,'<script\s+src="\./mihomo-control\.js(?:\?[^" ]*)?"\s*></script>','')
if (!$without.Contains('</body>')) { throw 'Zashboard index.html is missing </body>' }
$next=$without.Replace('</body>',$tag+'</body>')
if($next -cne $html){[IO.File]::WriteAllText($index,$next,(New-Object Text.UTF8Encoding($false)))}
Write-Output 'Installed Mihomo control panel extension.'
