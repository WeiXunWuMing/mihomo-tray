'use strict'
// Test the distribution scripts in a clean build, without invoking the real launcher or system proxy.
const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const http = require('node:http')
const {spawn} = require('node:child_process')
const {once} = require('node:events')
const root = process.argv[2]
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
    foreach ($function in $ast.FindAll({param($f) $f -is [Management.Automation.Language.FunctionDefinitionAst] -and $f.Name -in @('Test-HelperCommand','Read-ControlResponse','Get-ControllerSecret')},$false)) {
      . ([scriptblock]::Create($function.Extent.Text))
    }
    $key='a'*64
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
    const child=spawn(path.join(process.env.SystemRoot,'System32/WindowsPowerShell/v1.0/powershell.exe'),
      ['-NoProfile','-NonInteractive','-ExecutionPolicy','Bypass','-EncodedCommand',Buffer.from(code,'utf16le').toString('base64')],
      {cwd:root,windowsHide:true,env:{...process.env,TEST_HTTP:String(server.address().port)},stdio:['ignore','ignore','inherit']})
    assert.equal((await once(child,'exit'))[0],0)
  } finally { server.close() }
  console.log('PASS: helper identity, launcher errors, panel injection and Clash Verge defaults')
}
test().catch(e=>{console.error(e);process.exitCode=1})
