$ErrorActionPreference='Stop'
$root=Split-Path -Parent $PSScriptRoot
$dist=Join-Path $root 'zashboard\dist'
$source=Join-Path $PSScriptRoot 'panel-extension.js'
$target=Join-Path $dist 'mihomo-control.js'
if(!(Test-Path -LiteralPath (Join-Path $dist 'index.html'))){throw '找不到 Zashboard dist/index.html'}
Copy-Item -LiteralPath $source -Destination $target -Force
$index=Join-Path $dist 'index.html'
$html=[IO.File]::ReadAllText($index)
$version=(Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash.Substring(0,12)
$tag='<script src="./mihomo-control.js?v='+$version+'"></script>'
$next=[regex]::Replace($html,'<script\s+src="\./mihomo-control\.js(?:\?[^" ]*)?"\s*></script>',$tag)
if($next -eq $html){$next=$html.Replace('</body>','    '+$tag+[Environment]::NewLine+'  </body>')}
if($next -ne $html){[IO.File]::WriteAllText($index,$next,(New-Object Text.UTF8Encoding($false)))}
Write-Host 'Installed Mihomo control panel extension.'
