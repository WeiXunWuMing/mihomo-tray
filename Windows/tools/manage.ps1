param([ValidateSet('Menu','Run','Launch','LaunchBackground','Panel','Import','Egress','Stats')][string]$Action='Menu')
$ErrorActionPreference='Stop'
$root=Split-Path -Parent $PSScriptRoot
Set-Location -LiteralPath $root
$OutputEncoding=[Text.UTF8Encoding]::new()
[Console]::OutputEncoding=$OutputEncoding
$exe=Join-Path $root 'mihomo.exe'
$private=Join-Path $root 'private'
$file=Join-Path $private 'config.yaml'
$helper=Join-Path $PSScriptRoot 'control.cjs'
$helperTokenFile=Join-Path $private 'control.token'
$config=if(Test-Path -LiteralPath $file){[IO.File]::ReadAllText($file)}
function Protect-ConfigFolder {
    if(!(Test-Path -LiteralPath $private)){New-Item -ItemType Directory -Path $private | Out-Null}
    if ((Get-Item -LiteralPath $private -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) {throw '私人目录不能是链接。'}
    $me=[Security.Principal.WindowsIdentity]::GetCurrent().User
    $userRule="*$($me.Value):(OI)(CI)F"
    & icacls.exe $private /inheritance:r /grant:r $userRule '*S-1-5-18:(OI)(CI)F' | Out-Null
    if($LASTEXITCODE){throw '无法保护私人目录，请将程序解压到本机 NTFS 文件夹后重试。'}
    $actual=Get-Acl -LiteralPath $private
    $ids=@($actual.Access | ForEach-Object {$_.IdentityReference.Translate([Security.Principal.SecurityIdentifier]).Value})
    if(!$actual.AreAccessRulesProtected -or $ids.Count -ne 2 -or ($ids -notcontains $me.Value) -or ($ids -notcontains 'S-1-5-18')){throw '请在自己的 NTFS 本地文件夹中使用。'}
}
$base='http://127.0.0.1:19091'
function Get-LabListener {
    Get-NetTCPConnection -LocalPort 19091 -State Listen -ErrorAction SilentlyContinue |
        Where-Object { $_.LocalAddress -eq '127.0.0.1' -and (Get-Process -Id $_.OwningProcess).Path -eq $exe }
}
function Invoke-LabImport([string]$Mode,[string]$Data,[string]$Kind='normal') {
    if (Get-LabListener) { throw '请先在独立版窗口按 Ctrl+C 停止它。不会操作其他代理客户端。' }
    Protect-ConfigFolder
    $Data | & "$PSScriptRoot\node.exe" "$PSScriptRoot\import.cjs" $Mode $Kind
    if ($LASTEXITCODE) {throw '未应用更改。'}
}
function Start-ControlHelper {
    Protect-ConfigFolder
    $listener=Get-NetTCPConnection -LocalPort 19092 -State Listen -ErrorAction SilentlyContinue |
        Where-Object {$_.LocalAddress -eq '127.0.0.1'}
    if(!$listener){
        if(!(Test-Path -LiteralPath (Join-Path $PSScriptRoot 'node.exe'))){throw '缺少本地 Node.js 运行时。'}
        Start-Process -FilePath (Join-Path $PSScriptRoot 'node.exe') -ArgumentList @($helper) -WorkingDirectory $root -WindowStyle Hidden
        for($i=0;$i -lt 20;$i++){
            Start-Sleep -Milliseconds 200
            if((Test-Path -LiteralPath $helperTokenFile) -and (Get-NetTCPConnection -LocalPort 19092 -State Listen -ErrorAction SilentlyContinue | Where-Object {$_.LocalAddress -eq '127.0.0.1'}) ){break}
        }
    }
    if(!(Test-Path -LiteralPath $helperTokenFile)){throw '控制中心未启动。'}
    (Get-Content -LiteralPath $helperTokenFile -Raw).Trim()
}
function Install-ZashboardShortcut {
    $desktop=[Environment]::GetFolderPath('DesktopDirectory')
    if (!$desktop) { return }
    $shortcutPath=Join-Path $desktop 'Zashboard - Mihomo.lnk'
    $target=Join-Path $root 'MihomoLauncher.exe'
    if (!(Test-Path -LiteralPath $target)) { return }
    $shell=New-Object -ComObject WScript.Shell
    try {
        $shortcut=$shell.CreateShortcut($shortcutPath)
        $shortcut.TargetPath=$target
        $shortcut.WorkingDirectory=$root
        $shortcut.IconLocation="$target,0"
        $shortcut.Description='打开 Mihomo 独立版与 Zashboard 面板'
        $shortcut.Save()
    } finally {
        if ($shortcut) {[Runtime.InteropServices.Marshal]::ReleaseComObject($shortcut) | Out-Null}
        if ($shell) {[Runtime.InteropServices.Marshal]::ReleaseComObject($shell) | Out-Null}
    }
}
function Invoke-ControlEngine([string]$Token,[bool]$Enabled) {
    $req=[Net.HttpWebRequest]::Create('http://127.0.0.1:19092/api/engine')
    $req.Method='POST';$req.Proxy=$null;$req.ContentType='application/json';$req.Headers['X-Mihomo-Control-Token']=$Token
    $bytes=[Text.Encoding]::UTF8.GetBytes((@{enabled=$Enabled}|ConvertTo-Json -Compress));$req.ContentLength=$bytes.Length
    $stream=$req.GetRequestStream();$stream.Write($bytes,0,$bytes.Length);$stream.Close()
    $resp=$req.GetResponse();try{$reader=[IO.StreamReader]::new($resp.GetResponseStream());$result=$reader.ReadToEnd()|ConvertFrom-Json;$reader.Close();return $result}finally{$resp.Close()}
}
function Test-Installation {
    if ((Get-FileHash -LiteralPath $exe).Hash -ne 'A4FBF2B8BC2B5416CE2D0D392AC59F2E0A234EA4FCF635B66BD21E62EA9641B9') {throw '内核与已验证版本不一致。'}
    if (!(Test-Path -LiteralPath "$root\zashboard\dist\index.html")) {throw '缺少本地面板。'}
}
function Ensure-ControllerSecret {
    if (!(Test-Path -LiteralPath $file)) { return }
    $current=[IO.File]::ReadAllText($file)
    if ($current -match '(?mi)^secret:\s*["'']?[a-f0-9]{64}["'']?\s*$') { return }
    Protect-ConfigFolder
    '' | & "$PSScriptRoot\node.exe" "$PSScriptRoot\import.cjs" repair-secret
    if($LASTEXITCODE){throw '配置缺少控制器密钥，自动修复失败。'}
    $script:config=[IO.File]::ReadAllText($file)
}
function Open-Panel {
    $helperToken=Start-ControlHelper
    $currentConfig=[IO.File]::ReadAllText($file)
    $key=[regex]::Match($currentConfig,'(?mi)^secret:\s*["'']?([a-f0-9]{64})["'']?\s*$').Groups[1].Value
    if (!$key) {throw '未找到控制器密钥。'}
    $req=[Net.HttpWebRequest]::Create("$base/version")
    $req.Proxy=$null;$req.AllowAutoRedirect=$false;$req.Timeout=2000;$req.Headers['Authorization']="Bearer $key"
    $resp=$req.GetResponse();try{if([int]$resp.StatusCode -ne 200){throw '面板身份核验失败。'}}finally{$resp.Close()}
    $url="$base/ui/?hostname=127.0.0.1&port=19091&secret=$([uri]::EscapeDataString($key))&disableUpgradeCore=1&mihomoHelper=http%3A%2F%2F127.0.0.1%3A19092&mihomoToken=$([uri]::EscapeDataString($helperToken))"
    Start-Process -FilePath $url
}
function Read-MaskedValue([string]$Prompt) {
    $secure=Read-Host $Prompt -AsSecureString
    [Net.NetworkCredential]::new('', $secure).Password
}
try {
    $openPanel=$Action -eq 'Launch'
    if($Action -eq 'LaunchBackground'){$Action='Launch'}
    if ($Action -eq 'Menu') {
        Write-Host 'Mihomo    /    独立版 · 本机专用' -ForegroundColor Cyan
        if (!$config) {Write-Host '首次使用可直接选 1 启动，再用 Zashboard 右下角“设置”导入订阅和代理服务商。' -ForegroundColor Yellow}
        Write-Host '1  启动独立内核    2  打开 Zashboard    3  导入或更新节点    4  ISP 或住宅代理    5  流量统计'
        $choice=@{'1'='Run';'2'='Panel';'3'='Import';'4'='Egress';'5'='Stats'}[(Read-Host '输入编号，直接回车退出')]
        if (!$choice) {return}
        $Action=$choice
    }
    switch ($Action) {
        'Run' {
            if (Get-LabListener) {Write-Host '独立内核正在运行。选 2 打开面板。'; break}
            if(!$config){
                Protect-ConfigFolder
                '' | & "$PSScriptRoot\node.exe" "$PSScriptRoot\import.cjs" bootstrap
                if($LASTEXITCODE){throw '无法创建面板初始化配置。'}
                $config=[IO.File]::ReadAllText($file)
                Write-Host '首次启动已创建临时基础配置。请在 Zashboard 设置中导入自己的订阅。' -ForegroundColor Yellow
            }
            Ensure-ControllerSecret
            $ports=@(17901,19091)
            $net=[Net.NetworkInformation.IPGlobalProperties]::GetIPGlobalProperties()
            if ($net.GetActiveTcpListeners() | Where-Object {$_.Port -in $ports}) {throw '端口被占用，未停止任何进程。'}
            if (($net.GetActiveUdpListeners() | Where-Object {$_.Port -eq 17901})) {throw 'UDP 17901 被占用。'}
            Test-Installation
            Start-ControlHelper | Out-Null
            Write-Host '保留本窗口。双击 Panel.cmd 打开面板。在本窗口按 Ctrl+C 停止。' -ForegroundColor Cyan
            Write-Host '代理服务启动后会自动将 Windows 系统代理设为 127.0.0.1:17901，停止时恢复原设置。'
            & $exe -d $root -f $file
            if ($LASTEXITCODE) {throw '独立版已退出。'}
        }
        'Launch' {
            Install-ZashboardShortcut
            if(!$config){
                Protect-ConfigFolder
                '' | & "$PSScriptRoot\node.exe" "$PSScriptRoot\import.cjs" bootstrap
                if($LASTEXITCODE){throw '无法创建面板初始化配置。'}
            }
            Ensure-ControllerSecret
            Test-Installation
            $helperToken=Start-ControlHelper
            Invoke-ControlEngine $helperToken $true | Out-Null
            for($i=0;$i -lt 40;$i++){if(Get-LabListener){break};Start-Sleep -Milliseconds 250}
            if(!(Get-LabListener)){throw '代理服务启动失败，请检查配置文件。'}
            if($openPanel){Open-Panel}
        }
        'Panel' {
            if (!(Get-LabListener)) {throw '请先双击 Start.cmd 启动独立内核。'}
            Open-Panel
        }
        'Import' {
            Write-Host '仅导入节点，保留当前 AI 分流和落地代理。凭据明文保存在 private 目录。' -ForegroundColor Yellow
            $profileType=@{'1'='wms';'2'='normal'}[(Read-Host '1  WMSXWD    2  其他 Clash / Mihomo 订阅')]
            if(!$profileType){return}
            $source=Read-Host '1  本地 YAML 文件    2  官网 HTTPS 订阅链接（直连一次）    其他退出'
            if($source -eq '1'){
                $p=(Read-Host '文件路径').Trim('"')
                if ((Get-Item -LiteralPath $p).Length -gt 4MB){throw '文件过大。'}
                Invoke-LabImport 'file' ([IO.File]::ReadAllText((Get-Item -LiteralPath $p).FullName)) $profileType
            } elseif($source -eq '2'){
                $link=Read-MaskedValue '粘贴完整 HTTPS 地址后回车'
                $u=$null
                if(![Uri]::TryCreate($link,[UriKind]::Absolute,[ref]$u) -or $u.Scheme -ne 'https' -or $u.UserInfo -or $u.Fragment){throw '只接受 HTTPS 原始订阅地址。'}
                Write-Host "将向 $($u.Authority) 直连一次，不跳转，不重试。服务商可以看到本机公网 IP。"
                if((Read-Host '确认来自官网，输入 YES 继续') -ceq 'YES'){Invoke-LabImport 'https' $link $profileType}
            }
        }
        'Egress' {
            if(!$config){throw '请先选 3 导入自己的订阅。'}
            $name=@{'1'='ISP';'2'='住宅'}[(Read-Host '1  ISP    2  住宅')]
            if(!$name){return}
            $kind=@{'1'='socks5';'2'='http';'3'='remove'}[(Read-Host '1  SOCKS5    2  HTTP    3  移除')]
            if(!$kind){return}
            $p=@{name=$name;type=$kind}
            if($kind -ne 'remove'){
                $p.server=(Read-Host '代理地址，不含协议和端口').Trim()
                $p.port=[int](Read-Host '端口')
                $p.username=Read-Host '用户名'
                $p.password=Read-MaskedValue '密码'
            } else {Write-Host '移除后，失效的选择会回到组内首项。移除最后一条落地后 AI 改走 VPN 单跳。' -ForegroundColor Yellow}
            if((Read-Host '输入 YES 保存到本机配置') -ceq 'YES'){Invoke-LabImport 'exit' ($p | ConvertTo-Json -Compress)}
        }
        'Stats' {
            if(!$config){throw '请先选 3 导入自己的订阅。'}
            Write-Host '只读取本机控制器连接表，不修改规则或配置。按 Ctrl+C 可提前结束，默认采样 5 分钟。' -ForegroundColor Cyan
            & "$PSScriptRoot\node.exe" "$PSScriptRoot\stats.cjs"
            if ($LASTEXITCODE) {throw '流量统计未完成。'}
        }
    }
} catch {
    Write-Host ('操作未完成。'+$_.Exception.Message) -ForegroundColor Red
    exit 1
}
