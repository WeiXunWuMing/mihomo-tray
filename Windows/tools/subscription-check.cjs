'use strict'
// A real core and Windows DPAPI, with no system proxy, vendor, or public network operations.
const assert = require('node:assert/strict')
const fs = require('node:fs'), path = require('node:path'), cp = require('node:child_process')
const yaml = require('yaml')
const {setTimeout:wait} = require('node:timers/promises')
const {once} = require('node:events')
const root = path.dirname(__dirname)
const configFile = 'private/config.yaml', profile = 'private/profile-state.json'
const read = file => fs.readFileSync(file,'utf8')
const write = (file,value)=>fs.writeFileSync(file,JSON.stringify(value))

function fixture() {
  const assert=require('node:assert/strict'), fs=require('node:fs'), cp=require('node:child_process')
  const https=require('node:https'), http=require('node:http'), {Readable}=require('node:stream')
  const realSync=cp.spawnSync
  cp.spawnSync=(cmd,args)=>{
    assert(require('node:path').isAbsolute(cmd))
    if(cmd.endsWith('netstat.exe')) {
      const r=realSync(cmd,args,{windowsHide:true,encoding:'utf8',maxBuffer:8*1024*1024})
      r.stdout=r.stdout.split('\n').filter(row=>!row.includes(':19091 ')).join('\n')
        .replaceAll(':'+process.env.TEST_CONTROLLER+' ',':19091 ')
      return r
    }
    cmd=require('node:path').basename(cmd)
    if (cmd==='powershell.exe') {assert.match(args.at(-1),/InternetSetOption/);record('notify');return {status:0}}
    assert.equal(cmd,'reg.exe')
    const registry=JSON.parse(fs.readFileSync('private/registry'))
    const name=args[3]
    if(args[0]==='query') {
      const rows=Object.entries(registry).map(([k,v])=>'    '+k+'    '+(k==='ProxyEnable'?'REG_DWORD    0x'+v:'REG_SZ    '+v))
      return {status:0,stdout:[args[1].replace('HKCU','HKEY_CURRENT_USER'),...rows,''].join('\r\n')}
    }
    if(mode()==='reg-fail' && name==='ProxyOverride') return {status:1}
    const value=args[args.indexOf('/d')+1]
    if(args[0]==='delete') delete registry[name]
    else registry[name]=name==='ProxyEnable'?Number(value):value
    fs.writeFileSync('private/registry',JSON.stringify(registry))
    return {status:0}
  }
  const interval=global.setInterval
  global.setInterval=(cb,t)=>interval(cb,t===30000 ? 200 : t)
  const mode=()=>fs.readFileSync('private/mode','utf8')
  const record=event=>fs.appendFileSync('private/events',event+'\n')
  const spawn=cp.spawn
  cp.spawn=(cmd,args,options)=>{
    if (cmd.endsWith('mihomo.exe') && args[0]==='-d') record('start')
    return spawn(cmd,args,options)
  }
  const originalFetch=global.fetch
  global.fetch=async (url,options)=>{
    assert(url.startsWith('http://127.0.0.1:19091/'))
    if (url.includes('/configs?')) {
      record('reload')
      if(mode()==='reject' && JSON.parse(options.body).payload.includes('192.0.2.4')) return {ok:false}
    }
    return originalFetch(url.replace(':19091/',':'+process.env.TEST_CONTROLLER+'/'),options)
  }
  const reply=(callback,body,status=200)=>{
    const stream=Readable.from([Buffer.from(JSON.stringify(body))])
    stream.headers={'profile-update-interval':'2'}
    stream.statusCode=status
    callback(stream)
    return stream
  }
  const routes=require('./tools/routes.cjs'), updates=require('./tools/updates.cjs')
  const crypto=require('node:crypto'), {publicKey,privateKey}=crypto.generateKeyPairSync('ed25519')
  const verify=updates.verifyRules
  updates.verifyRules=(bytes,remote)=>verify(bytes,remote,publicKey)
  const sign=bytes=>crypto.sign(null,bytes,privateKey).toString('base64')
  let rev=4
  https.get=(url,opts,callback)=>{
    if(url.hostname!=='raw.githubusercontent.com') return reply(callback,[{domain:'client.example.org',ip:'192.0.2.2'}])
    const name=require('node:path').basename(url.pathname)
    const files=Object.fromEntries(routes.downloads.map(n=>[n,fs.readFileSync('rules/'+n)]))
    for(const key of routes.files) files[key]=Buffer.from('rules: []')
    if(name==='manifest.json') {
      const payload=routes.manifest(files), proxyBypass=JSON.parse(fs.readFileSync('private/bypass'))
      rev++
      const sequenceSignature=sign(updates.ruleSequence(rev,payload))
      const bypassSignature=sign(updates.bypassSequence(rev,payload,proxyBypass))
      if (mode()==='tampered') proxyBypass.push('tampered.example')
      return reply(callback,{payload,signature:sign(Buffer.from(payload)),rev,sequenceSignature,proxyBypass,bypassSignature})
    }
    const stream=Readable.from([files[name]])
    stream.statusCode=200
    callback(stream)
    return stream
  }
  let session=0,sequence=0
  https.request=http.request=(url,opts,callback)=>{
    assert.equal(opts.agent,false)
    const headers=opts.headers
    return {on(){}, end(body){
      if(url.hostname==='ali.xiajunhuagong.cn'){
        assert.equal(url.protocol,'https:')
        assert.equal(headers['User-Agent'],'wmsxwd123')
        assert.equal(headers.wmsxwd1,'2.0.0')
        assert.equal(headers.Accept,'application/json')
        if(url.pathname.endsWith('/login')) {
          assert.equal(JSON.parse(body).password,'fixture-password')
          record('login')
          return reply(callback,{data:{auth_data:'fixture-session-'+(++session)}})
        }
        assert(url.pathname.endsWith('/getSubscribe'))
        assert.equal(headers.Authorization,'fixture-session-'+session)
        record('metadata')
        if(mode()==='revoked' || (mode()==='expired' && session===2)) return reply(callback,{},401)
        const address=(mode()==='tls'?'https':'http')+'://example.org/sub?fixture-'+(++sequence)
        return reply(callback,{data:{subscribe_url:address}})
      }
      assert.equal(headers.Authorization,undefined)
      if(url.pathname==='/sub') {
        assert.equal(headers['User-Agent'],'wmsxwd123 clash.meta/1.0')
        assert.equal(headers.wmsxwd1,'2.0.0')
        assert.equal(headers.Accept,'*/*')
        assert.equal(url.search,'?fixture-'+sequence)
      } else {
        assert.equal(headers.wmsxwd1,undefined)
        assert.equal(headers['User-Agent'],'clash.meta/1.19.33')
      }
      record('download')
      if(mode()==='redirect') return reply(callback,{},302)
      if(mode()==='empty') return reply(callback,{proxies:[]})
      const node={name:'A客户端',type:'anytls',server:'192.0.2.8',password:'fixture-node',port:443}
      if(mode()==='ordinary') return reply(callback,{proxies:[{...node,name:'A'}]})
      if(['due','reject'].includes(mode())) node.server='192.0.2.4'
      const other={...node,name:'B客户端',server:mode()==='missing'?'unmapped.example.org':'client.example.org'}
      if(mode()==='removed') return reply(callback,{proxies:[node]})
      return reply(callback,{proxies:[node,other],rules:['MATCH,DIRECT'],'mixed-port':1,tun:{enable:true}})
    }}
  }
  require('./tools/control.cjs')
}

async function port() {
  const s=require('node:net').createServer()
  s.listen(0,'127.0.0.1'); await once(s,'listening')
  const p=s.address().port
  s.close()
  return p
}

async function test(){
  process.chdir(root)
  assert(!fs.existsSync('private'))
  const control=await port(), api=await port(), mixed=await port()
  const key=require('node:crypto').randomBytes(32).toString('hex')
  const c=yaml.parse(read('tools/template.yaml'))
  Object.assign(c,{'external-controller':'127.0.0.1:'+api,secret:key,'mixed-port':mixed,proxies:[],hosts:{'custom.example.org':'192.0.2.88'}})
  const {importNodes,setExit}=require('./import.cjs')
  importNodes(JSON.stringify({proxies:[{name:'A客户端',type:'anytls',server:'192.0.2.7',password:'fixture-node',port:443}]}),c,true)
  assert.equal(c.hosts['custom.example.org'],'192.0.2.88')
  setExit(c,{name:'ISP',type:'socks5',server:'192.0.2.9',port:12345})
  fs.mkdirSync('private')
  const prior={ProxyEnable:0,ProxyServer:'127.0.0.1:32101',ProxyOverride:'saved.test;*.example.org'}
  const registry=()=>JSON.parse(read('private/registry'))
  write('private/registry',prior)
  const bypassFile='rules/'+require('./routes.cjs').bypassFile
  const bundled=read(bypassFile)
  fs.writeFileSync(configFile,'# local comment\n'+yaml.stringify(c).replace('secret: '+key,'secret: "'+key+'"'))
  const mode=name=>fs.writeFileSync('private/mode',name)
  const count=name=>read('private/events').split('\n').filter(v=>v===name).length
  mode('ok')
  const child=cp.spawn(process.execPath,['-e','('+fixture.toString()+')()'],{cwd:root,windowsHide:true,
    env:{...process.env,MIHOMO_HELPER_PORT:String(control),TEST_CONTROLLER:String(api)},stdio:['ignore','ignore','inherit']})
  async function request(route,body,ok=true) {
    const r=await fetch('http://127.0.0.1:'+control+'/api/'+route,{method:body?'POST':'GET',
      headers:{'X-Mihomo-Control-Token':read('private/control.token')},body:JSON.stringify(body),signal:AbortSignal.timeout(30000)})
    const data=await r.json()
    assert.equal(r.ok,ok,route+': '+(data.error || data.message || r.status))
    assert.doesNotMatch(JSON.stringify(data),/fixture-session|fixture-password|fixture-token|fixture-user|sealed/)
    return data
  }
  const sub=(action,body={},ok=true)=>request('subscription',{action,...body},ok)
  const core=async (route,options={})=>fetch('http://127.0.0.1:'+api+'/'+route,{headers:{Authorization:'Bearer '+key},...options})
  const selector='proxies/'+encodeURIComponent('🔒 WMSXWD 客户端')
  const credentials={kind:'wms',hours:3,email:'fixture-user@example.org',password:'fixture-password',renew:true}
  try {
    for(let i=0;i<60 && !fs.existsSync('private/control.token');i++) await wait(100)
    await wait(100)
    const socket=require('node:net').createServer()
    await new Promise(resolve=>socket.listen(mixed,'127.0.0.1',resolve))
    try {
      assert.match((await request('engine',{enabled:true},false)).error,/占用/)
      assert.equal((await request('state')).windowsProxyOwned,false)
    } finally { socket.close() }
    await request('engine',{enabled:true})
    assert.equal(registry().ProxyOverride,['<local>',...JSON.parse(bundled).proxyBypass].join(';'))
    assert.equal((await request('state')).windowsProxyOwned,true)
    assert.equal((await request('state')).subscriptionUpdate.enabled,false)
    const old=read(configFile)
    await sub('enable',credentials,false)
    assert.equal(count('download'),0)
    assert.equal(read(configFile),old)
    const enabled=await sub('enable',{...credentials,allowHttp:true})
    assert.match(enabled.message,/客户端 2 · 映射 1/)
    assert.equal(count('reload'),1)
    assert.equal((await (await core(selector)).json()).all.length,2)
    assert.equal((await core(selector,{method:'PUT',body:JSON.stringify({name:'B客户端'})})).status,204)
    const good=read(configFile), cfg=yaml.parse(good)
    assert(good.includes('# local comment'))
    assert.deepEqual(cfg.rules,c.rules)
    assert.equal(cfg.hosts['client.example.org'],'192.0.2.2')
    assert.equal(cfg.hosts['custom.example.org'],'192.0.2.88')
    assert.equal(cfg.proxies[0]['dialer-proxy'],'🔗 AI 前置')
    assert.equal(cfg['mixed-port'],mixed)
    assert.equal(cfg.tun.enable,false)
    assert.doesNotMatch(read(profile),/fixture-user|fixture-password|fixture-session|example.org/)
    mode('expired')
    await sub('refresh')
    assert.equal(count('login'),3)
    assert.equal(count('reload'),1)
    assert.equal(read(configFile),good)
    mode('ordinary')
    const priorDownloads=count('download')
    const missing=await sub('refresh',{},false)
    assert.match(missing.error,/收到 1 个节点.*0 个客户端.*保留原来的 2 个/)
    assert.equal(count('download'),priorDownloads+1)
    assert.equal(count('reload'),1)
    assert.equal(read(configFile),good)
    mode('tls')
    await sub('refresh')
    assert.equal(count('reload'),1)
    for (const name of ['redirect','empty','removed','missing','reject']) {
      mode(name)
      await sub('refresh',{},false)
      assert.equal(read(configFile),good)
    }
    assert.equal((await (await core(selector)).json()).now,'B客户端')
    mode('due')
    const settings=JSON.parse(read(profile))
    settings.refresh.next=1
    write(profile,settings)
    for(let i=0;i<100 && JSON.parse(read(profile)).refresh.next===1;i++) await wait(150)
    const state=(await request('state')).subscriptionUpdate
    assert.equal(state.next-state.last,2*3600000,state.note)
    assert(read(configFile).includes('192.0.2.4'))
    assert.equal((await (await core(selector)).json()).now,'B客户端')
    await sub('disable')
    assert(!JSON.parse(read(profile)).refresh)
    mode('ok')
    await sub('enable',{...credentials,renew:false,allowHttp:true})
    mode('revoked')
    await sub('refresh',{},false)
    assert.equal(count('login'),4)
    assert.equal((await request('state')).subscriptionUpdate.next,null)
    await sub('disable')
    mode('ok')
    await sub('enable',{kind:'normal',hours:5,url:'http://example.org'},false)
    await sub('enable',{kind:'normal',hours:5,url:'https://example.org/fixture-token'})
    assert.doesNotMatch(read(profile),/fixture-token/)
    await sub('refresh')
    const stopped=await request('engine',{enabled:false})
    assert.equal(stopped.state.windowsProxyEnabled,false)
    assert.equal(stopped.state.engineRunning,false)
    assert.deepEqual(registry(),prior)
    await request('import',{kind:'normal',mode:'file',data:JSON.stringify({proxies:cfg.proxies.slice(1)})})
    assert.equal((await request('state')).subscriptionUpdate.enabled,false)
    // Start as a legacy installation and update rules without releasing the listener.
    fs.unlinkSync(bypassFile)
    await request('engine',{enabled:true})
    const original=registry(), before=read(configFile)
    assert.equal(original.ProxyOverride,'<local>')
    const list=['*.steampowered.com','store.example.org']
    write('private/bypass',list)
    const check=()=>request('rules/check')
    const apply=async(ok=true)=>request('rules/update',{checkId:(await check()).checkId},ok)
    mode('reg-fail')
    await apply(false)
    assert.equal(read(configFile),before)
    assert(!fs.existsSync(bypassFile))
    assert.deepEqual(registry(),original)
    mode('ok')
    const notifications=count('notify'), starts=count('start')
    await apply()
    assert.equal(count('notify'),notifications+1)
    assert.deepEqual(registry(),{...original,ProxyOverride:'<local>;*.steampowered.com;store.example.org'})
    assert.deepEqual(JSON.parse(read(bypassFile)).proxyBypass,list)
    assert.equal((await check()).updateAvailable,false)
    const reloads=count('reload')
    write('private/bypass',[])
    mode('tampered')
    assert.match((await request('rules/check',undefined,false)).error,/签名/)
    assert.deepEqual(JSON.parse(read(bypassFile)).proxyBypass,list)
    mode('ok')
    await apply()
    assert.deepEqual(registry(),original)
    assert.equal(count('reload'),reloads)
    assert.equal(count('notify'),notifications+2)
    write('private/bypass',list)
    await apply()
    assert.equal((await request('state')).windowsProxyOwned,true)
    assert.equal((await core('version')).status,200)
    assert.equal(count('start'),starts)
    await request('engine',{enabled:false})
    assert.deepEqual(registry(),prior)
    await request('engine',{enabled:true})
    assert.equal(registry().ProxyOverride,'<local>;*.steampowered.com;store.example.org')
    const external={...prior,ProxyEnable:1}
    write('private/registry',external)
    write('private/bypass',[])
    await apply()
    await request('engine',{enabled:false})
    assert.deepEqual(registry(),external)
    write('private/bypass',list)
    await apply()
    assert.deepEqual(registry(),external)
    await request('engine',{enabled:true})
    assert.equal(registry().ProxyOverride,'<local>;*.steampowered.com;store.example.org')
    await request('engine',{enabled:false})
    assert.deepEqual(registry(),external)
    console.log('PASS: signed proxy bypass, live update, rollback, WinInet notification, restore and external proxy')
    console.log('PASS: DPAPI, one-use URL, session renewal, scheduled refresh, actual hot reload, selections, rollback, import reset')
  } finally {
    await request('engine',{enabled:false}).catch(()=>{})
    child.kill()
    await wait(300)
    fs.writeFileSync(bypassFile,bundled)
    fs.rmSync('private',{recursive:true,force:true})
  }
}
test().catch(e=>{console.error(e);process.exitCode=1})
