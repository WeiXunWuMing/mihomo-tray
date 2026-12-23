'use strict'
// Stage-only integration test. The preload intercepts every engine, registry and GitHub operation.
const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const cp = require('node:child_process')
const delay = require('node:timers/promises').setTimeout
const root = process.cwd()
function fixture() {
  assert(fs.existsSync('.isolated-control-test'))
  const spawn = cp.spawn
  let engine
  const timer=global.setTimeout
  const timeout=process.env.TEST_ROLLBACK==='timeout'
  global.setTimeout=(fn,ms,...args)=>timer(fn,ms===300 ? 2 : timeout && ms===45000 ? 1500 : ms,...args)
  cp.spawnSync = (cmd,args) => {
    assert(path.isAbsolute(cmd))
    cmd=path.basename(cmd)
    if (cmd==='netstat.exe') {
      const external=fs.existsSync('private/external')
      const id=external ? 1234 : engine?.exitCode===null && !engine.killed && engine.pid
      return {status:0,stdout:id ? [19091,32100].map(n=>' TCP   127.0.0.1:'+n+'  0.0.0.0:0   LISTENING    '+
        (n===32100 && fs.existsSync('private/foreign-port') ? id+1 : id)).join('\r\n') : ''}
    }
    const fault='private/fail'
    const op=cmd==='powershell.exe'?'notify':args[0]==='query'?'query':args[0]+':'+args[3]
    const error=fs.existsSync(fault) && fs.readFileSync(fault,'utf8')
    if (error===op) return {status:1,stderr:'simulated failure'}
    if (error==='ignore:'+op) return {status:0}
    if (cmd === 'powershell.exe') {
      if(args.at(-1).includes('EXPECTED_CORE')) return {status:0}
      assert.match(args.at(-1),/InternetSetOption/)
      fs.appendFileSync('private/notifications','1')
      return {status:0}
    }
    if (cmd === 'reg.exe') {
      const file='private/registry.json'
      const values=JSON.parse(fs.readFileSync(file,'utf8'))
      const name=args[3]
      if (args[0]==='query') {
        const rows=Object.entries(values).map(([key,v])=>'    '+key+'    '+(key==='ProxyEnable'?'REG_DWORD    0x'+v:'REG_SZ    '+v))
        return {status:0,stdout:[args[1].replace('HKCU','HKEY_CURRENT_USER'),...rows,''].join('\r\n')}
      }
      assert(['ProxyEnable','ProxyServer','ProxyOverride'].includes(name))
      if (args[0]==='delete') delete values[name]
      else {
        assert.equal(args[0],'add')
        const value=args[args.indexOf('/d')+1]
        values[name]=name==='ProxyEnable'?Number(value):value
      }
      if (error==='takeover:'+op) Object.assign(values,{ProxyEnable:1,ProxyServer:'127.0.0.1:19998',ProxyOverride:'other.test'})
      fs.writeFileSync(file,JSON.stringify(values))
      return {status:0}
    }
    assert.equal(args[0],'-t')
    return {status:0}
  }
  cp.spawn = (cmd,args,options) => {
    if (path.basename(args[0])==='stats.cjs') {
      const child=spawn(process.execPath,['-e','setInterval(()=>{},1000)'],{...options,env:{...process.env,NODE_OPTIONS:''}})
      fs.appendFileSync('private/samplers',child.pid+'\n')
      return child
    }
    if (path.basename(cmd)==='mihomo.exe') {
      engine=spawn(process.execPath,['-e','setInterval(()=>{},1000)'],{...options, env:{...process.env,NODE_OPTIONS:''}})
      fs.appendFileSync('starts',process.pid+' '+engine.pid+'\n')
      return engine
    }
    assert.equal(path.basename(args[0]),'control.cjs')
    return spawn(cmd,args,options)
  }
  global.fetch = async (url,opts) => {
    assert.equal(opts.headers.Authorization,'Bearer fake')
    if(url.endsWith('/configs')) return {ok:true,json:async()=>({'mixed-port':fs.existsSync('private/missing-port')?0:32100})}
    if (fs.existsSync('private/external')) return {ok:true}
    return {ok:!!engine && !engine.killed && engine.exitCode===null && !fs.existsSync('private/unready')}
  }
  require('node:https').get=(url,opts,callback)=>{
    const file=path.basename(url.pathname)
    assert(['manifest.json','app.gz','launcher.gz'].includes(file))
    const stream=require('node:stream').Readable.from([fs.readFileSync(path.join(process.env.TEST_RELEASE,file))])
    stream.statusCode=200
    callback(stream)
    return stream
  }
  if(process.send) {
    if (process.env.TEST_ROLLBACK==='1') process.exit(3)
    // Simulate lost readiness after the replacement has started a core and changed the proxy.
    if (timeout) process.send=()=>true
    const t=setInterval(()=>{if(fs.existsSync('stop-test')) process.exit()},100)
    t.unref()
  }
}
async function main(){
  const release=process.argv[2]
  assert.equal(path.basename(root),'Windows')
  assert.match(path.basename(path.dirname(root)),/^Build-[a-f0-9]{32}$/)
  assert(!fs.existsSync('private'))
  const original=fs.readFileSync('tools/versions.json')
  const test=JSON.parse(original)
  test.app.rev--
  test.app.sha='0'.repeat(64)
  fs.writeFileSync('tools/versions.json',JSON.stringify(test))
  fs.writeFileSync('.isolated-control-test','1')
  fs.mkdirSync('private')
  const config="secret: 'fake'\nmixed-port: 32100\n"
  fs.writeFileSync('private/config.yaml',config)
  const regFile='private/registry.json'
  const registry=()=>JSON.parse(fs.readFileSync(regFile,'utf8'))
  const same=!!process.env.TEST_ROLLBACK
  const prior={ProxyEnable:1,ProxyServer:same?'127.0.0.1:32100':'127.0.0.1:32101',ProxyOverride:'saved.test'}
  fs.writeFileSync(regFile,JSON.stringify(prior))
  const env={...process.env,MIHOMO_HELPER_PORT:'19194',NODE_OPTIONS:'--require "'+__filename.replaceAll('\\','/')+'"',TEST_RELEASE:release}
  const child=cp.spawn(process.execPath,['tools/control.cjs'],{windowsHide:true,env,stdio:['ignore','ignore','inherit']})
  const api=async (name,body,status=200)=>{
    const token=fs.readFileSync('private/control.token','utf8').trim()
    const r=await fetch('http://127.0.0.1:19194/api/'+name,{method:body?'POST':'GET',
      headers:{'X-Mihomo-Control-Token':token},body:JSON.stringify(body),signal:AbortSignal.timeout(3000)})
    assert.equal(r.status,status,'test HTTP '+r.status)
    return r.json()
  }
  try {
    for(let i=0;i<40&&!fs.existsSync('private/control.token');i++) await delay(100)
    await delay(200)
    const started=await api('engine',{enabled:true})
    assert(started.state.engineOwned)
    assert.equal(started.state.loadedAppSha,test.app.sha)
    fs.writeFileSync('tools/versions.json',original)
    const overlay=await api('state')
    assert.notEqual(overlay.loadedAppSha,overlay.updates.local.app.sha)
    fs.writeFileSync('tools/versions.json',JSON.stringify(test))
    await api('engine',{enabled:true})
    assert.equal(fs.readFileSync('private/notifications','utf8'),'1')
    const {updates}=await api('update/check')
    assert.deepEqual(updates.available.software,['app'])
    const manual=process.env.TEST_PROXY
    const replacement={ProxyEnable:1,ProxyServer:'127.0.0.1:19997',ProxyOverride:'external.test'}
    if (manual) fs.writeFileSync(regFile,JSON.stringify(manual==='off'?{...registry(),ProxyEnable:0}:replacement))
    await api('update/install',{channel:'software',id:updates.id,confirm:true},202)
    for(let i=0;i<100;i++) {
      await delay(150)
      const next=await api('state').catch(()=>null)
      if(!next || next.updates.busy || !next.engineOwned) continue
      if(process.env.TEST_ROLLBACK) {
        assert.match(next.updates.note,/回滚/)
        assert.equal(next.updates.failed,true)
        assert.equal(next.updates.local.app.rev,test.app.rev)
      } else assert.equal(next.updates.local.app.rev,test.app.rev+1)
      assert.equal(next.loadedAppSha,next.updates.local.app.sha)
      const starts=fs.readFileSync('starts','utf8').trim().split('\n')
      assert.equal(starts.length,process.env.TEST_ROLLBACK==='timeout'?3:2)
      if(starts.length===3) {
        const pid=Number(starts[1].split(' ')[1])
        assert.throws(()=>process.kill(pid,0),{code:'ESRCH'},'orphaned engine after timeout')
      }
      assert.equal(fs.readFileSync('private/config.yaml','utf8'),config)
      if(manual) {
        await delay(1500)
        await api('engine',{enabled:true})
        if(manual==='off') assert.equal(registry().ProxyEnable,0)
        else assert.deepEqual(registry(),replacement)
        assert(!(await api('engine',{enabled:false})).state.engineRunning)
        assert.equal(fs.readFileSync('private/notifications','utf8'),manual==='off'?'11':'1')
        console.log('PASS: kept proxy choice '+manual+' through '+(same?'rollback':'upgrade'))
        return
      }
      const stopped=await api('engine',{enabled:false})
      assert.equal(stopped.state.engineRunning,false)
      assert.equal(stopped.state.windowsProxyEnabled,!same)
      assert.deepEqual(registry(),{...prior,ProxyEnable:same?0:1})
      const notifications=starts.length===3?'111111':'1111'
      assert.equal(fs.readFileSync('private/notifications','utf8'),notifications)
      assert(!JSON.parse(fs.readFileSync('private/control-settings.json')).proxyBackup)
      // A different application taking over during the session must win.
      await api('engine',{enabled:true})
      const other={ProxyServer:'127.0.0.1:19999',ProxyEnable:1,ProxyOverride:'external.test'}
      fs.writeFileSync(regFile,JSON.stringify(other))
      await api('engine',{enabled:true})
      assert.deepEqual(registry(),other,'reopening the panel replaced another proxy')
      assert.equal((await api('engine',{enabled:false})).state.windowsProxyEnabled,true)
      assert.deepEqual(registry(),other)
      assert.equal(fs.readFileSync('private/notifications','utf8'),notifications+'1')
      if (process.env.TEST_ROLLBACK==='1') await proxyFailures(api,regFile,registry,{...prior,ProxyServer:'127.0.0.1:32101'})
      if (!same) await checkLifecycle(api,registry,other)
      console.log('PASS: isolated helper handoff with running engine stub, rollback='+(process.env.TEST_ROLLBACK||'no'))
      return
    }
    throw Error('helper handoff timed out')
  } finally {
    fs.writeFileSync('stop-test','1')
    await delay(500)
    if(child.exitCode===null) child.kill()
    await delay(200)
    fs.writeFileSync('tools/versions.json',original)
    for(const file of ['stop-test','starts','.isolated-control-test']) fs.rmSync(file,{force:true})
    fs.rmSync('private',{recursive:true,force:true})
  }
}
async function checkLifecycle(api,registry,prior) {
  for(const flag of ['foreign-port','missing-port']) {
    fs.writeFileSync('private/'+flag,'')
    const result=await api('engine',{enabled:true},400)
    assert.match(result.error,/端口/)
    assert.equal((await api('state')).engineRunning,false)
    assert.deepEqual(registry(),prior)
    fs.unlinkSync('private/'+flag)
  }
  fs.writeFileSync('private/unready','')
  const failed=await api('engine',{enabled:true},400)
  assert.match(failed.error,/启动超时/)
  const idle=await api('state')
  assert(!idle.engineRunning && !idle.engineOwned)
  assert.deepEqual(registry(),prior)
  fs.unlinkSync('private/unready')
  assert((await api('engine',{enabled:true})).state.windowsProxyOwned)
  assert((await api('setting',{name:'stats',value:true})).state.statsRunning)
  const paused=(await api('engine',{enabled:false})).state
  assert(paused.statsEnabled && !paused.statsRunning)
  assert((await api('engine',{enabled:true})).state.statsRunning)
  assert.equal(fs.readFileSync('private/samplers','utf8').trim().split('\n').length,2)
  await api('engine',{enabled:false})
  assert.deepEqual(registry(),prior)
  fs.writeFileSync('private/external','')
  const running=async expected=>{
    for (let i=0;i<35;i++) {
      await delay(80)
      if ((await api('state')).statsRunning===expected) return
    }
    throw Error('external stats transition failed')
  }
  await running(true)
  fs.unlinkSync('private/external')
  await running(false)
  assert.deepEqual(registry(),prior)
  console.log('PASS: startup timeout cleanup, retry, stats pause and resume')
}
async function proxyFailures(api,file,registry,prior) {
  const settings=()=>JSON.parse(fs.readFileSync('private/control-settings.json','utf8'))
  const put=values=>fs.writeFileSync(file,JSON.stringify(values))
  const fail=op=>fs.writeFileSync('private/fail',op)
  const toggle=(enabled,status)=>api('engine',{enabled},status)
  const off={...prior,ProxyEnable:0}
  put(prior)
  await toggle(true)
  put({...registry(),ProxyEnable:0})
  await toggle(true)
  assert.equal(registry().ProxyEnable,0)
  await toggle(false)
  assert.deepEqual(registry(),off,'manual off must retain the old address and exceptions')
  put(prior)
  await toggle(true)
  put({...registry(),ProxyOverride:'custom.test'})
  await toggle(false)
  assert.deepEqual(registry(),{...prior,ProxyOverride:'custom.test'})
  for (const op of ['query','add:ProxyServer','add:ProxyOverride','add:ProxyEnable','ignore:add:ProxyEnable']) {
    put(off)
    fail(op)
    await toggle(true,400)
    fail('')
    assert.equal((await api('state')).engineRunning,false)
    assert(!settings().systemProxyEnabled)
    assert.deepEqual(registry(),off,'rollback '+op)
  }
  for (const op of ['query','add:ProxyEnable','add:ProxyOverride','add:ProxyServer','ignore:add:ProxyOverride']) {
    const original=op==='add:ProxyOverride'?prior:off
    put(original)
    await toggle(true)
    fail(op)
    await toggle(false,400)
    assert(settings().proxyBackup,'missing recovery state for '+op)
    assert((await api('state')).proxyRestorePending)
    fail('')
    for(let i=0;i<40 && settings().proxyBackup;i++) await delay(75)
    assert(!settings().proxyBackup,'restore stalled for '+op)
    assert.deepEqual(registry(),original,'incomplete restore '+op)
  }
  // Address and exceptions can both be absent on a clean Windows account.
  put({})
  await toggle(true)
  fail('delete:ProxyOverride')
  await toggle(false,400)
  assert(settings().proxyBackup)
  fail('')
  await api('proxy/retry',{})
  assert.deepEqual(registry(),{ProxyEnable:0})
  put(off)
  await toggle(true)
  fail('takeover:add:ProxyEnable')
  await toggle(false,400)
  fail('')
  await api('proxy/retry',{})
  assert.deepEqual(registry(),{ProxyEnable:1,ProxyServer:'127.0.0.1:19998',ProxyOverride:'other.test'})
  put({})
  fail('notify')
  const started=await toggle(true)
  assert(started.state.engineRunning && started.state.windowsProxyOwned && started.state.proxyNotifyPending)
  fail('')
  assert.equal((await api('proxy/retry',{})).state.proxyNotifyPending,false)
  fail('notify')
  assert((await toggle(false)).state.proxyNotifyPending)
  fail('')
  assert.equal((await api('proxy/retry',{})).state.proxyNotifyPending,false)
  assert.deepEqual(registry(),{ProxyEnable:0})
  console.log('PASS: manual off, apply rollback, partial restore, retry and notification failures')
}
if(require.main===module) main().catch(e=>{console.error(e.message);process.exitCode=1})
else fixture()
