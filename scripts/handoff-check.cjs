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
  cp.spawnSync = (cmd,args) => {
    if (cmd === 'powershell.exe') {
      assert.match(args.at(-1),/InternetSetOption/)
      fs.appendFileSync('private/notifications','1')
      return {status:0}
    }
    if (cmd === 'reg.exe') {
      const file='private/registry.json'
      const values=JSON.parse(fs.readFileSync(file,'utf8'))
      const name=args[3]
      assert(['ProxyEnable','ProxyServer','ProxyOverride'].includes(name))
      if (args[0]==='query') {
        const v=values[name]
        if (v===undefined) return {status:1}
        return {status:0,stdout:'    '+name+'    '+(name==='ProxyEnable'?'REG_DWORD    0x'+v:'REG_SZ    '+v)+'\r\n'}
      }
      if (args[0]==='delete') delete values[name]
      else {
        assert.equal(args[0],'add')
        const value=args[args.indexOf('/d')+1]
        values[name]=name==='ProxyEnable'?Number(value):value
      }
      fs.writeFileSync(file,JSON.stringify(values))
      return {status:0}
    }
    assert.equal(args[0],'-t')
    return {status:0}
  }
  cp.spawn = (cmd,args,options) => {
    if (path.basename(cmd)==='mihomo.exe') {
      engine=spawn(process.execPath,['-e','setInterval(()=>{},1000)'],{...options, env:{...process.env,NODE_OPTIONS:''}})
      fs.appendFileSync('starts',process.pid+' '+engine.pid+'\n')
      return engine
    }
    assert.equal(path.basename(args[0]),'control.cjs')
    return spawn(cmd,args,options)
  }
  global.fetch = async () => ({ok:!!engine && !engine.killed && engine.exitCode===null})
  require('node:https').get=(url,opts,callback)=>{
    const file=path.basename(url.pathname)
    assert(['manifest.json','app.gz'].includes(file))
    const stream=require('node:stream').Readable.from([fs.readFileSync(path.join(process.env.TEST_RELEASE,file))])
    stream.statusCode=200
    callback(stream)
    return stream
  }
  if(process.send) {
    if (process.env.TEST_ROLLBACK) process.exit(3)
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
  fs.writeFileSync('private/config.yaml','secret: fake\nmixed-port: 32100\n')
  const regFile='private/registry.json'
  const registry=()=>JSON.parse(fs.readFileSync(regFile,'utf8'))
  const same=!!process.env.TEST_ROLLBACK
  const prior={ProxyEnable:1,ProxyServer:same?'127.0.0.1:32100':'127.0.0.1:32101',ProxyOverride:'saved.test'}
  fs.writeFileSync(regFile,JSON.stringify(prior))
  const env={...process.env,MIHOMO_HELPER_PORT:'19194',NODE_OPTIONS:'--require "'+__filename.replaceAll('\\','/')+'"',TEST_RELEASE:release}
  const child=cp.spawn(process.execPath,['tools/control.cjs'],{windowsHide:true,env,stdio:['ignore','ignore','inherit']})
  const api=async (name,body)=>{
    const token=fs.readFileSync('private/control.token','utf8').trim()
    const r=await fetch('http://127.0.0.1:19194/api/'+name,{method:body?'POST':'GET',
      headers:{'X-Mihomo-Control-Token':token},body:JSON.stringify(body),signal:AbortSignal.timeout(3000)})
    assert(r.ok,'test HTTP '+r.status)
    return r.json()
  }
  try {
    for(let i=0;i<40&&!fs.existsSync('private/control.token');i++) await delay(100)
    await delay(200)
    const started=await api('engine',{enabled:true})
    assert(started.state.engineOwned)
    const {updates}=await api('update/check')
    assert.deepEqual(updates.available.software,['app'])
    await api('update/install',{channel:'software',id:updates.id,confirm:true})
    for(let i=0;i<100;i++) {
      await delay(150)
      const next=await api('state').catch(()=>null)
      if(!next || next.updates.busy || !next.engineOwned) continue
      if(process.env.TEST_ROLLBACK) {
        assert.match(next.updates.note,/回滚/)
        assert.equal(next.updates.local.app.rev,test.app.rev)
      } else assert.equal(next.updates.local.app.rev,test.app.rev+1)
      assert.equal(fs.readFileSync('starts','utf8').trim().split('\n').length,2)
      assert.equal(fs.readFileSync('private/config.yaml','utf8'),'secret: fake\nmixed-port: 32100\n')
      const stopped=await api('engine',{enabled:false})
      assert.equal(stopped.state.engineRunning,false)
      assert.equal(stopped.state.windowsProxyEnabled,!same)
      assert.deepEqual(registry(),{...prior,ProxyEnable:same?0:1})
      assert.equal(fs.readFileSync('private/notifications','utf8'),'1111')
      assert(!JSON.parse(fs.readFileSync('private/control-settings.json')).proxyBackup)
      // A different application taking over during the session must win.
      await api('engine',{enabled:true})
      const other={ProxyServer:'127.0.0.1:19999',ProxyEnable:1,ProxyOverride:'external.test'}
      fs.writeFileSync(regFile,JSON.stringify(other))
      assert.equal((await api('engine',{enabled:false})).state.windowsProxyEnabled,true)
      assert.deepEqual(registry(),other)
      assert.equal(fs.readFileSync('private/notifications','utf8'),'11111')
      console.log('PASS: isolated '+(process.env.TEST_ROLLBACK?'helper rollback':'helper handoff')+' with running engine stub')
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
if(require.main===module) main().catch(e=>{console.error(e.message);process.exitCode=1})
else fixture()
