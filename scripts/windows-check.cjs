'use strict'
// Test the distribution scripts in a clean build, without invoking the real launcher or system proxy.
const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const http = require('node:http')
const {spawn} = require('node:child_process')
const {once} = require('node:events')
const root = process.argv[2]
const repair=fs.readFileSync(path.join(root,'RepairSecret.cmd'),'utf8')
assert.match(repair,/^@echo off\r\nsetlocal\r\nchcp 65001 >nul\r\n/)
assert(!repair.replaceAll('\r\n','').includes('\n'))
assert.equal(repair.match(/^ *pause\r?$/gm).length,2)
assert.equal(path.basename(root),'Windows')
assert.match(path.basename(path.dirname(root)),/^Build-[a-f0-9]{32}$/)
const script = fs.readFileSync(path.join(__dirname,'../integrations/clash-verge/extension.js'),'utf8')
for (const [name,exit] of [['node','ISP'],['node-客户端','ISP'],['node-客户端','住宅']]) {
  const code = script.replace('const exits = [];', 'const exits = []; Object.assign('+
    (exit==='ISP'?'isp':'home')+',{server:"example.test",port:1080});')
  const result = require('node:vm').runInNewContext(code+'\nmain({proxies:[{name,type:"ss"}],rules:["MATCH,DIRECT"]})',{name})
  const first = group => result['proxy-groups'].find(g=>g.name===group).proxies[0]
  assert.equal(first('AI · 默认'),'AI · '+exit)
  assert.equal(first('AI · 前置节点'),name==='node' ? name : 'WMSXWD · 客户端')
  assert.equal(result.proxies[1]['dialer-proxy'],'AI · 前置节点')
}
async function test(){
  const server=http.createServer((req,res)=>{
    if (req.url==='/connections') {
      assert.equal(req.headers.authorization,'Bearer fixture')
      return res.end('{"connections":[]}')
    }
    res.writeHead(Number(req.url.slice(1)),{'Content-Type':'application/json; charset=utf-8'})
    res.end(JSON.stringify({ok:true,error:'fixture failure'}))
  })
  server.listen(0,'127.0.0.1')
  await once(server,'listening')
  const code=String.raw`
    $ErrorActionPreference='Stop'
    $ProgressPreference='SilentlyContinue'
    $helper='X:\stage folder\tools\control.cjs'
    $errors=$null
    $ast=[Management.Automation.Language.Parser]::ParseFile((Resolve-Path tools\manage.ps1),[ref]$null,[ref]$errors)
    if ($errors) {throw $errors[0]}
    foreach ($function in $ast.FindAll({param($f) $f -is [Management.Automation.Language.FunctionDefinitionAst] -and $f.Name -in @('Test-HelperCommand','Read-ControlResponse','Get-ControllerSecret','Get-MixedPort','Test-IdleUpgrade','Ensure-ControllerSecret')},$false)) {
      . ([scriptblock]::Create($function.Extent.Text))
    }
    $key='a'*64
    $state=@{engineOwned=$false;engineRunning=$false;statsRunning=$false;updates=@{local=@{app=@{sha='new'}}}}
    if (!(Test-IdleUpgrade $state)) { throw 'old helper not detected' }
    $state.loadedAppSha='new'
    if (Test-IdleUpgrade $state) { throw 'unchanged helper' }
    $state.loadedAppSha='old'
    if (!(Test-IdleUpgrade $state)) {throw 'old version not detected'}
    foreach ($flag in 'engineOwned','engineRunning','statsRunning','proxyRestorePending','proxyNotifyPending') {
      $state[$flag]=$true
      if (Test-IdleUpgrade $state) {throw $flag}
      $state[$flag]=$false
    }
    $state.updates.busy=$true
    if (Test-IdleUpgrade $state) { throw 'update already busy' }
    foreach ($value in '7891','"7891"','7891    # custom') {
      if ((Get-MixedPort ('mixed-port: '+$value+[Environment]::NewLine+'mode: rule')) -ne 7891) {throw 'mixed-port'}
    }
    $blocked=$false
    try { Get-MixedPort 'mode: rule' } catch { $blocked=$true }
    if (!$blocked) { throw 'missing mixed-port' }
    foreach ($value in '19091','19092','0','7891#bad','invalid') {
      $blocked=$false
      try { Get-MixedPort ('mixed-port: '+$value) } catch { $blocked=$true }
      if (!$blocked) { throw 'invalid mixed-port' }
    }
    $file=(Resolve-Path tools\template.yaml).Path
    $exe='X:\fixture\mihomo.exe'
    function Get-Process { [pscustomobject]@{Path=$exe} }
    $blocked=$false
    try { Ensure-ControllerSecret } catch { $blocked=$_.Exception.Message -match '未修改密钥' }
    if (!$blocked) { throw 'live secret repair' }
    function Get-Process { [pscustomobject]@{Path=$null} }
    $listener=[Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback,0)
    $listener.Start()
    try {
      $body=(Get-Command Ensure-ControllerSecret).ScriptBlock.ToString().Replace('19091',[string]$listener.LocalEndpoint.Port)
      $blocked=$false
      try { & ([scriptblock]::Create($body)) } catch { $blocked=$_.Exception.Message -match '未修改密钥' }
      if (!$blocked) {throw 'inaccessible elevated core'}
    } finally { $listener.Stop() }
    foreach ($q in @('',"'",'"')) {
      if ((Get-ControllerSecret ('secret: '+$q+$key+$q+' # comment')) -ne $key) {throw 'incorrect secret'}
    }
    foreach ($flag in '',' --idle',' --resume') {
      if (!(Test-HelperCommand ('node.exe "'+$helper+'"'+$flag))) {throw 'helper command rejected'}
    }
    if ((Test-HelperCommand ('node.exe "'+$helper+'" --other')) -or (Test-HelperCommand 'node.exe X:\other\control.cjs')) {throw 'unexpected owner'}
    foreach ($status in 200,400,401) {
      $req=[Net.HttpWebRequest]::Create('http://127.0.0.1:'+$env:TEST_HTTP+'/'+$status)
      $req.Proxy=$null
      $req.Timeout=3000
      $detail=''
      try { $reply=Read-ControlResponse $req } catch { $detail=$_.Exception.Message }
      if ($status -eq 200 -and (!$reply.ok -or $detail)) {throw 'state unavailable'}
      if ($status -eq 400 -and $detail -ne 'fixture failure') {throw "missing error detail $detail"}
      if ($status -eq 401 -and $detail -notmatch '认证失败') {throw 'missing auth error'}
    }
    $index=(Resolve-Path zashboard\dist\index.html).Path
    $html=[IO.File]::ReadAllText($index)
    try {
      [IO.File]::WriteAllText($index,$html.Replace('</body>','<script src="./mihomo-control.js?v=old"></script></body>'))
      & .\tools\install-panel-extension.ps1
      $first=[IO.File]::ReadAllText($index)
      & .\tools\install-panel-extension.ps1
      if ([regex]::Matches($first,'src="\./mihomo-control\.js').Count -ne 1 -or $first -cne [IO.File]::ReadAllText($index)) {throw 'duplicate injection'}
    } finally { [IO.File]::WriteAllText($index,$html) }
  `
  try {
    const file=path.join(root,'stats-once.json')
    const stats=spawn(process.execPath,['tools/stats.cjs','--once','--output',file],{cwd:root,windowsHide:true,
      env:{...process.env,MIHOMO_SECRET:'fixture',MIHOMO_CONTROLLER:'http://127.0.0.1:'+server.address().port}})
    assert.equal((await once(stats,'exit'))[0],0)
    assert.equal(JSON.parse(fs.readFileSync(file,'utf8')).samples,1)
    fs.unlinkSync(file)
    const child=spawn(path.join(process.env.SystemRoot,'System32/WindowsPowerShell/v1.0/powershell.exe'),
      ['-NoProfile','-NonInteractive','-ExecutionPolicy','Bypass','-EncodedCommand',Buffer.from(code,'utf16le').toString('base64')],
      {cwd:root,windowsHide:true,env:{...process.env,TEST_HTTP:String(server.address().port)},stdio:['ignore','ignore','inherit']})
    assert.equal((await once(child,'exit'))[0],0)
  } finally { server.close() }
  console.log('PASS: helper identity, launcher errors, panel injection and Clash Verge defaults')
}
test().catch(e=>{console.error(e);process.exitCode=1})
