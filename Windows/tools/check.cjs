// Local integration test. Only fake proxies and an isolated cache are passed to Mihomo.
const assert = require('node:assert/strict')
const fs = require('node:fs'), path = require('node:path'), http = require('node:http')
const net = require('node:net'), { spawn, spawnSync } = require('node:child_process')
const { once } = require('node:events'), { setTimeout: wait } = require('node:timers/promises')
const yaml = require('yaml')
const root = path.dirname(__dirname), host = '127.0.0.1'
const key = require('node:crypto').randomBytes(32).toString('hex')
const read = name => fs.readFileSync(path.join(root, name))
const panelExtension = read('tools/panel-extension.js').toString()
assert.match(panelExtension, /sessionStorage\.setItem\(sessionKey/)
assert.match(panelExtension, /window\.addEventListener\('load'/)
assert.match(panelExtension, /history\.replaceState\(null, '', current\)/)
const listen = async s => { s.listen(0, host); await once(s, 'listening'); return s.address().port }
const free = async () => { const s = net.createServer(); const p = await listen(s); s.close(); return p }

async function testPanel() {
  const elements = new Map(), calls = []
  const get = key => {
    if (!elements.has(key)) elements.set(key, { dataset: {}, style:{}, querySelector: get, contains: () => true })
    return elements.get(key)
  }
  const parent = { appendChild: el => elements.set(el.id, el) }
  const profile = { configured:true, type:'socks5', server:'example.com', port:1080, hasUsername:true, hasPassword:true }
  const saved = { subscription:{ kind:'wms', nodes:36 }, egress:{ ISP:profile } }
  const subscriptionUpdate = { enabled:false }
  let windowsProxyEnabled = false
  const proxyState = {}
  const polls = []
  const fetch = async url => {
    const endpoint = new URL(url).pathname
    calls.push(endpoint)
    if (endpoint === '/api/rules/update') return {ok:true,json:async()=>({result:{files:1}})}
    if (endpoint === '/api/engine') return {ok:true,json:async()=>({state:{engineRunning:false,windowsProxyEnabled,saved}})}
    if (endpoint === '/api/proxy/retry') return {ok:true,json:async()=>({state:{saved,engineRunning:false,windowsProxyEnabled:false}})}
    return { ok:true, json:async () => endpoint === '/api/state' ? { saved, subscriptionUpdate, routeUpdates:true, engineRunning:true,...proxyState } :
      calls.length === 2 ? { changed:[] } : { changed:['ippure.com → ISP'], checkId:'mock' } }
  }
  require('node:vm').runInNewContext(panelExtension, {
    URL, fetch, setTimeout:cb=>polls.push(cb), location:{href:'http://127.0.0.1:19091/?mihomoToken=mock'}, window:{addEventListener(){}},
    document:{createElement:get, getElementById(){}, head:parent, body:parent}
  })
  get('mihomo-control-entry').onclick()
  assert.equal(get('.mi-content').inert,true)
  await new Promise(resolve => setImmediate(resolve))
  assert.equal(get('.mi-content').inert,false)
  assert.deepEqual(calls,['/api/state'])
  for (const port of [19091,19092]) {
    get('[data-network-port]').value=port
    await get('[data-network-port-save]').onclick()
    assert.match(get('.mi-status').textContent,/保留/)
    assert.deepEqual(calls,['/api/state'])
  }
  assert.doesNotMatch(get('div').innerHTML,/data-github-token|data-steam-direct/)
  assert.match(get('[data-saved-subscription]').textContent,/WMSXWD.*36/)
  assert.equal(get('[data-auto-wms]').hidden,false)
  assert.equal(get('[data-auto-now]').hidden,true)
  assert.equal(get('[data-auto-off]').hidden,true)
  assert.equal(get('[data-auto-details]').hidden,false)
  assert.equal(get('[data-egress-type]').value,'socks5')
  assert.equal(get('[data-egress-server]').value,profile.server)
  for(const field of ['user','pass']){
    const input=get('[data-egress-'+field+']')
    assert.equal(input.value,'')
    assert.match(input.placeholder,/••••/)
  }
  get('[data-egress-name]').value='住宅'
  get('[data-egress-name]').onchange()
  assert.equal(get('[data-egress-server]').value,'')
  await get('[data-rules-check]').onclick()
  assert.deepEqual(calls,['/api/state','/api/rules/check'])
  assert.equal(get('[data-rules-update]').disabled,true)
  await get('[data-rules-check]').onclick()
  assert.match(get('[data-rules-status]').textContent,/ippure.com → ISP/)
  assert.equal(get('[data-rules-update]').disabled,false)
  await get('[data-rules-update]').onclick()
  assert.deepEqual(calls.slice(2),['/api/rules/check','/api/rules/update'])
  assert.equal(get('[data-rules-status]').textContent,'已更新 1 项规则')
  assert.equal(get('[data-install-software]').disabled,true)
  assert.equal(get('[data-install-core]').disabled,true)
  for (const [kind,next,label] of [['wms',Date.now()+3600000,'自动更新已开启 · WMSXWD'],['normal',null,'自动更新已暂停 · Clash / Mihomo']]) {
    saved.subscription.kind=kind
    Object.assign(subscriptionUpdate,{enabled:true,last:Date.now(),next})
    get('mihomo-control-entry').onclick()
    await new Promise(resolve=>setImmediate(resolve))
    assert.equal(get('[data-auto-label]').textContent,label,get('.mi-status').textContent)
    assert.equal(get('[data-auto-now]').hidden,false)
    assert.equal(get('[data-auto-off]').hidden,false)
    assert.equal(get('[data-import-kind]').value,kind)
  }
  const toggle = get('[data-setting="engine"]')
  await toggle.onclick()
  assert.match(get('.mi-status').textContent,/Windows 手动代理已关闭/)
  windowsProxyEnabled=true
  get('mihomo-control-entry').onclick()
  await new Promise(resolve=>setImmediate(resolve))
  await toggle.onclick()
  assert.match(get('.mi-status').textContent,/Windows 手动代理仍开启/)
  for (const [flags,expected] of [
    [{windowsProxyEnabled:false},/手动代理已关闭/],
    [{windowsProxyEnabled:true,windowsProxyOwned:false},/使用其他代理/],
    [{windowsProxyOwned:true,network:{port:32100}},/127\.0\.0\.1:32100/],
    [{proxyNotifyPending:true},/刷新失败/],
    [{engineRunning:false,proxyRestorePending:true},/尚未恢复/]
  ]) {
    Object.assign(proxyState,flags)
    get('mihomo-control-entry').onclick()
    await new Promise(resolve=>setImmediate(resolve))
    assert.match(get('.mi-engine-note').textContent,expected)
    if (flags.proxyNotifyPending || flags.proxyRestorePending) {
      const retry=get('[data-proxy-retry]')
      assert(!retry.hidden)
      assert.equal(polls.length,1)
      if (flags.proxyNotifyPending) {
        proxyState.proxyNotifyPending=false
        await polls.shift()()
        assert.match(get('.mi-engine-note').textContent,/127\.0\.0\.1:32100/)
      } else {
        await retry.onclick()
        await polls.shift()()
      }
      assert(retry.hidden)
      assert.equal(polls.length,0)
    }
  }
  const before = { app:{version:'R10'},launcher:{version:'R10'},mihomo:{version:'1'},zashboard:{version:'2'} }
  const update = { local:before, remote:{app:{version:'R11',sha:'new'}}, available:{software:['app'],core:[]}, id:'test',notes:'UI' }
  let result = {local:before,available:{}}
  const vm = { URL, AbortSignal, setTimeout:cb=>cb(), location:{href:'http://127.0.0.1:19091/?mihomoToken=mock'}, window:{addEventListener(){},confirm:()=>true},
    document:{createElement:get, getElementById(){}, head:parent, body:parent},
    fetch: async url => ({ok:true,json:async()=>({updates:url.endsWith('check') ? update : result})}) }
  require('node:vm').runInNewContext(panelExtension,vm)
  get('mihomo-control-entry').onclick()
  await new Promise(resolve=>setImmediate(resolve))
  assert.equal(get('[data-install-software]').disabled,true)
  await get('[data-update-check]').onclick()
  assert.match(get('[data-versions-software]').textContent,/R10 → R11/)
  assert.equal(get('[data-install-software]').disabled,false)
  assert.equal(get('[data-install-core]').disabled,true)
  const installed = { ...before, app:update.remote.app }
  for (const [local,note] of [[before,'更新失败，文件已回滚'],[installed,'回滚不完整，请从备份恢复'],[installed,'更新已完成']]) {
    await get('[data-update-check]').onclick()
    result = {...update,local,note,available:local===before?update.available:{}}
    await get('[data-install-software]').onclick()
    const status=get('[data-update-status]').textContent
    if (note.includes('回滚')) assert.equal(status,note)
    else assert.match(status,/更新完成/)
  }
  get('[data-import-kind]').value='normal'
  get('[data-import-kind]').onchange()
  assert.equal(get('[data-auto-wms]').hidden,true)
  assert.equal(get('[data-auto-normal]').hidden,false)
  await get('[data-update-check]').onclick()
  let pollsAfterClose=0
  vm.fetch=async url=>{
    if (url.endsWith('install')) {
      get('div').remove=()=>{}
      get('.mi-close').onclick()
    } else pollsAfterClose++
    return {ok:true,json:async()=>({updates:result})}
  }
  await get('[data-install-software]').onclick()
  assert.equal(pollsAfterClose,0)
  let resumed=0
  vm.fetch=async()=>({ok:true,json:async()=>({updates:++resumed===1?{...update,busy:true,auto:false}:result})})
  get('mihomo-control-entry').onclick()
  await new Promise(resolve=>setImmediate(resolve))
  assert.equal(resumed,2)
  assert(!get('[data-update-check]').disabled)
  assert.match(get('[data-update-status]').textContent,/更新完成/)
  let copied=''
  vm.navigator={clipboard:{writeText:async text=>{copied=text}}}
  get('div').querySelectorAll=()=>[]
  vm.fetch=async()=>({ok:true,json:async()=>({samples:2,unmatched:[],domains:[{host:'chatgpt.com',total:8,
    routes:[{kind:'二跳（推断）',vpn:'美国05',exit:'ISP',download:6,upload:2,connections:1,route:'token=private'}]}]})})
  await get('[data-report]').onclick()
  assert.match(get('[data-report-table]').innerHTML,/美国05.*ISP.*二跳（推断）/)
  await get('[data-report-copy]').onclick()
  assert.match(copied,/chatgpt\.com/)
  assert.match(copied,/ISP/)
  assert.doesNotMatch(copied,/美国05|private/)
  vm.fetch=async()=>{throw Error('offline')}
  require('node:vm').runInNewContext(panelExtension,vm)
  get('mihomo-control-entry').onclick()
  await new Promise(resolve=>setImmediate(resolve))
  assert.equal(get('.mi-content').inert,true)
  assert.match(get('.mi-status').textContent,/offline/)
}

async function test() {
  await testPanel()
  assert.ok(fs.existsSync(path.join(root,'MihomoLauncher.exe')), 'Mihomo launcher is missing')
  const privateFile=path.join(root,'private','config.yaml')
  const c = yaml.parse(read(fs.existsSync(privateFile)?'private/config.yaml':'tools/template.yaml').toString(), { logLevel: 'silent' })
  if(!c.secret)c.secret=key
  assert.equal(c['external-controller'],host + ':19091')
  assert.equal(c['mixed-port'],17901)
  assert.equal(c['allow-lan'],false)
  assert.equal(c.tun.enable || c.dns.enable || c.tun['auto-route'],false)
  assert.ok(/^[0-9a-f]{64}$/.test(c.secret))
  const names = c['proxy-groups'].map(g => g.name)
  const [vpn, first, ai, download] = names
  const group = name => c['proxy-groups'].find(g => g.name === name)
  const vpns = group(vpn).proxies
  const clientGroup = group('🔒 WMSXWD 客户端')
  for(const id of [vpn,first,ai]) assert.ok(!group(id).hidden)
  const hasClients = clientGroup && (c.proxies||[]).some(p=>p.name.includes('客户端'))
  if(hasClients) assert.equal(vpns[0],clientGroup.name)
  if((c.proxies||[]).length) assert.ok(vpns.slice(hasClients?1:0).every(n=>c.proxies.some(p=>p.name===n && !p['dialer-proxy'] && !['direct','reject'].includes(p.type))))
  for(const p of (c.proxies||[]).filter(p=>p['dialer-proxy'])) assert.equal(p['dialer-proxy'], first)
  for(const g of [first, download]) assert.ok(group(g).proxies.every(n=>n===vpn || vpns.includes(n)))
  assert.ok(!JSON.stringify(c).includes('127.0.0.1:789'))
  assert.ok(Object.entries(c['rule-providers']).every(([id,p])=>p.type==='file' || (id.startsWith('kit-') && p.type==='inline')))
  const ruleIndex=name=>c.rules.findIndex(r=>r.startsWith(name))
  const d=ruleIndex('RULE-SET,download,'), de=ruleIndex('RULE-SET,download-extra,'), gd=ruleIndex('RULE-SET,game-download,'), aiRule=ruleIndex('DOMAIN-SUFFIX,openai.com,')
  assert.ok(d>=0 && de>d && gd>de && aiRule>gd)
  for(const i of [d,de,gd]) { assert.equal(c.rules[i].split(',').at(-1),download); assert.equal(c.rules[i+1].split(',').at(-1),'REJECT') }
  const {importNodes,setExit,parseEgress,repairSecret,refreshPlan}=require('./import.cjs')
  const repaired=structuredClone(c); delete repaired.secret
  assert.equal(repairSecret(repaired),true)
  assert.match(repaired.secret,/^[a-f0-9]{64}$/)
  assert.equal(repairSecret(repaired),false)
  assert.deepEqual(parseEgress({name:'ISP',raw:'http://user:pass@example.com:8080'}),{name:'ISP',type:'http',server:'example.com',port:8080,username:'user',password:'pass'})
  assert.deepEqual(parseEgress({name:'住宅',raw:`type: socks5\nserver: proxy.example.com\nport: 1080\nusername: u\npassword: p`}),{name:'住宅',type:'socks5',server:'proxy.example.com',port:1080,username:'u',password:'p'})
  assert.throws(()=>parseEgress({name:'ISP',raw:'direct://example.com:80'}))
  for (const suffix of [':80','']) assert.equal(parseEgress({name:'ISP',raw:'http://u:p@example.com'+suffix}).port,80)
  assert.throws(()=>parseEgress({name:'ISP',raw:'https://u:p@example.com:443'}),/HTTPS/)
  assert.throws(()=>parseEgress({name:'ISP',raw:'type: http\ntls: true\nserver: example.com\nport: 443'}),/HTTPS/)
  assert.throws(()=>parseEgress({name:'ISP',raw:'socks5://u:p@example.com'}))
  const fixture=yaml.parse(read('tools/template.yaml').toString(), { logLevel: 'silent' })
  fixture.proxies=[]
  const fake05={type:'anytls',name:'美国05-客户端',port:443,server:'192.0.2.8',password:'mock'}
  const fixtureNode={...fake05,name:'新加坡01-客户端',server:'mapping.example.org'}
  const sub=(nodes,hosts={})=>JSON.stringify({proxies:nodes,hosts,tun:{enable:true},'mixed-port':7890,rules:['MATCH,DIRECT']})
  const legacy=structuredClone(fixture)
  for (const g of legacy['proxy-groups']) g.proxies.push('DIRECT')
  const imported=refreshPlan(yaml.stringify(legacy),sub([fake05]),false,{})
  assert.match(imported.note,/AI 分组|新增/)
  assert(!imported.config['proxy-groups'].some(g=>g.proxies.includes('DIRECT')))
  const custom=structuredClone(fixture)
  custom['proxy-groups'][5].proxies.push('DIRECT')
  importNodes(sub([fake05]),custom)
  assert(custom['proxy-groups'][5].proxies.includes('DIRECT'))
  assert.equal(importNodes(sub([{...fake05,name:'普通节点'}]),fixture).nodes,1)
  assert.ok(!fixture['proxy-groups'][0].hidden)
  assert.equal(fixture['proxy-groups'][4].hidden,true)
  assert.deepEqual(fixture['proxy-groups'][4].proxies,[vpn])
  const ordinary=JSON.stringify(fixture)
  for(const g of fixture['proxy-groups'].slice(0,5)) g.hidden=true
  // A scheduled refresh must persist the same legacy visibility migration as manual import.
  for(const [name,wms] of [['普通节点',false],[fake05.name,true]]) {
    const incoming=sub([{...fake05,name}])
    const plan=refreshPlan(yaml.stringify(fixture),incoming,wms,{})
    assert.ok(plan.content,'legacy selectors still need migration with unchanged nodes')
    const migrated=yaml.parse(plan.content)
    assert.deepEqual(migrated['proxy-groups'].slice(0,5).map(g=>!!g.hidden),[false,false,false,true,!wms])
    assert.equal(refreshPlan(plan.content,incoming,wms,{}).content,undefined)
    migrated['proxy-groups'][1].hidden=true
    const edited=yaml.stringify(migrated)
    const changed=refreshPlan(edited,sub([{...fake05,name,server:'192.0.2.33'}]),wms,{})
    assert.equal(yaml.parse(changed.content)['proxy-groups'][1].hidden,true,'preserve individual hidden groups')
  }
  const noUs=structuredClone(c); noUs.proxies=[]
  const onlyClient={...fake05,name:'日本01-客户端'}
  assert.equal(importNodes(sub([onlyClient]),noUs,true).preferred,onlyClient.name)
  assert.equal(importNodes(sub([fake05,fixtureNode]),fixture,true).skipped,1)
  assert.throws(()=>importNodes(sub([{...fake05,'dialer-proxy':'DIRECT'}]),fixture))
  assert.throws(()=>importNodes(sub([{...fake05,server:'127.0.0.1'}]),fixture))
  assert.equal(importNodes(sub([fixtureNode,fake05],{'mapping.example.org':'192.0.2.1'}),fixture,true).mapped,1)
  const externalMapped=structuredClone(c); externalMapped.proxies=[]
  assert.equal(importNodes(sub([fixtureNode]),externalMapped,true,{'mapping.example.org':'192.0.2.1'}).mapped,1)
  externalMapped.hosts['private.example']=['192.0.2.5','192.0.2.7']
  importNodes(sub([fake05],{'private.example':'192.0.2.1'}),externalMapped)
  assert.deepEqual(externalMapped.hosts,{'private.example':['192.0.2.5','192.0.2.7']})
  for(const id of [vpn,first,ai,clientGroup.name]) assert.ok(!fixture['proxy-groups'].find(g=>g.name===id).hidden)
  assert.deepEqual(fixture['proxy-groups'][4].proxies,[fixtureNode.name,fake05.name])
  assert.equal(fixture['proxy-groups'][0].proxies[0],clientGroup.name)
  assert.equal(fixture.tun.enable,false)
  assert.deepEqual(fixture.rules,c.rules)
  fixture['proxy-groups'][2].proxies=[vpn]
  const land={type:'http',server:'192.0.2.88',port:8080,username:'',password:''}
  setExit(fixture,{...land,name:'住宅'})
  setExit(fixture,{...land,name:'ISP'})
  assert.equal(fixture['proxy-groups'][2].proxies[0],'住宅')
  const ispFirst=structuredClone(c)
  ispFirst.proxies=[]
  ispFirst['proxy-groups'][2].proxies=[vpn]
  setExit(ispFirst,{...land,name:'ISP',username:'original',password:'old'})
  const edit={...land,name:'ISP',type:'socks5',keepCredentials:true,password:'new'}
  setExit(ispFirst,edit)
  assert.deepEqual(ispFirst.proxies[0],{...land,name:'ISP',type:'socks5',username:'original',password:'new',udp:false,'dialer-proxy':first})
  assert.throws(()=>setExit(ispFirst,{...edit,port:8181}))
  assert.throws(()=>setExit(ispFirst,{...edit,server:'other.example.com'}))
  assert.throws(()=>setExit(ispFirst,{...edit,name:'住宅'}))
  assert.equal(ispFirst['proxy-groups'][2].proxies[0],'ISP')
  const groups=ispFirst['proxy-groups']
  groups[2].proxies=[vpn,'DIRECT','ISP']
  groups[5].proxies=['DIRECT',ai,vpn]
  setExit(ispFirst,edit)
  assert.deepEqual(groups[2].proxies,[vpn,'DIRECT','ISP'])
  assert.deepEqual(groups[5].proxies,['DIRECT',ai,vpn])
  setExit(ispFirst,{...land,name:'住宅'})
  assert.deepEqual(groups[5].proxies,['DIRECT',ai,vpn,'住宅'])
  setExit(ispFirst,{name:'住宅',type:'remove'})
  assert.deepEqual(groups[2].proxies,[vpn,'DIRECT','ISP'])
  assert.deepEqual(groups[5].proxies,['DIRECT',ai,vpn])
  setExit(fixture,{name:'住宅',type:'remove'})
  assert.equal(fixture['proxy-groups'][2].proxies[0],'ISP')
  assert.ok(!fixture['proxy-groups'].some(g=>g.proxies.includes('住宅')))
  const seen = [], vpnMock = http.createServer()
  const localDirect = net.createServer(s => s.once('data', () => s.end('DIRECT')))
  let blocked = false, snapshot, observe
  vpnMock.on('connect',(req, sock) => {
    sock.on('error',()=>{})
    seen.push(req.url)
    if (req.url !== '192.0.2.1:1080') {
      sock.once('data',()=>sock.end('VPN'))
      return sock.write('HTTP/1.1 200 OK\r\n\r\n')
    }
    if (blocked) return sock.end('HTTP/1.1 502 Bad Gateway\r\n\r\n')
    sock.write('HTTP/1.1 200 OK\r\n\r\n')
    sock.once('data', () => {
      sock.write(Buffer.from([5,0]))
      sock.once('data', b => {
        if (b[0]!==5 || ![1,3].includes(b[3])) return sock.destroy()
        const address=b[3]===1 ? b.subarray(4,8).join('.') : b.subarray(5,5+b[4]).toString()
        seen.push(address+':'+b.readUInt16BE(b[3]===1 ? 8 : 5+b[4]))
        sock.once('data',async()=>{
          if (!snapshot) snapshot=await observe().catch(()=>null)
          sock.end('ISP')
        })
        sock.write(Buffer.from([5,0,0,1,127,0,0,1,1,1]))
      })
    })
  })
  const sandbox = fs.mkdtempSync(path.join(root,'check-'))
  let core
  try {
    const port = await listen(vpnMock), api = await free(), mixed = await free()
    const base = 'http://'+host+':'+api
    const fake = {name:'mock-vpn',type:'http',server:host,port}
    c.proxies = [fake, {name:'ISP',type:'socks5',server:'192.0.2.1',port:1080,'dialer-proxy':first}]
    group(vpn).proxies = [fake.name]
    clientGroup.proxies = [fake.name]
    clientGroup.hidden = fixture['proxy-groups'][4].hidden
    for(const n of [first,download]) group(n).proxies = [vpn,fake.name]
    group(ai).proxies=['ISP',vpn]
    for(const g of c['proxy-groups'].slice(4)) if(g.proxies.includes(ai)) g.proxies=[ai,vpn,'ISP']
    const {mergeRoutes}=require('./routes.cjs')
    const source={'isp.yaml':'rules:\n  - DOMAIN-SUFFIX,ippure.com,ISP\n  - DOMAIN-SUFFIX,ippure.com,REJECT'}
    const next=mergeRoutes(yaml.stringify(c),source)
    assert.deepEqual(next.changed,['ippure.com → ISP'])
    assert.deepEqual(mergeRoutes(next.content,source).changed,[])
    Object.assign(c,yaml.parse(next.content))
    assert.ok(c.rules.includes('GEOSITE,steam,DIRECT'))
    const detached=structuredClone(c)
    setExit(detached,{name:'ISP',type:'remove'})
    assert.ok(!detached.rules.includes('RULE-SET,kit-isp,ISP') && detached.rules.includes('RULE-SET,kit-isp,REJECT'))
    setExit(detached,{...land,name:'ISP'})
    assert.deepEqual(detached.rules,c.rules)
    for(const f of ['rules','geosite.dat','geoip.metadb']) fs.cpSync(path.join(root,f),path.join(sandbox,f),{recursive:true})
    fs.mkdirSync(path.join(sandbox,'zashboard'))
    fs.cpSync(path.join(root,'zashboard','dist'),path.join(sandbox,'zashboard','dist'),{recursive:true})
    assert.equal(spawnSync(path.join(root,'mihomo.exe'),['-t','-d',sandbox,'-f','-'],{input:ordinary,windowsHide:true,timeout:10000}).status,0)
    const cfg = {mode:'rule','allow-lan':false,'bind-address':host,'mixed-port':mixed,sniffer:fixture.sniffer,
      'external-controller':host+':'+api, 'external-ui':c['external-ui'],secret:key,
      'geo-auto-update':false, profile:{'store-selected':false}, proxies:c.proxies,
      'proxy-groups':c['proxy-groups'],'rule-providers':c['rule-providers'],rules:c.rules.map(r=>r==='GEOIP,CN,DIRECT'?r+',no-resolve':r),hosts:{'chatgpt.com.example.org':'192.0.2.2'}}
    const directPort = await listen(localDirect)
    const directHosts = ['store.steampowered.com','steamcommunity.com','steampipe.akamaized.net','www.counter-strike.net',
      'us.download.nvidia.com','download.windowsupdate.com','3.au.download.windowsupdate.com','kv801.prod.do.dsp.mp.microsoft.com']
    for (const name of directHosts) cfg.hosts[name] = host
    // Prevent the ordinary loopback exception from masquerading as a direct match.
    cfg.rules.splice(cfg.rules.indexOf('RULE-SET,download,📥 下载节点'),0,'DST-PORT,'+directPort+',REJECT')
    const downloads = ['uk.download.nvidia.com','sub.us.download.nvidia.com','hatch-api.meta.ai','hatch.metaaivm.com',
      'muse.ai','meta.graph.meta.com','services.helium.imput.net']
    // A fallback VPN connection must not pass as a download rule hit.
    cfg.rules.splice(cfg.rules.indexOf('RULE-SET,download-extra,REJECT')+1,0,...downloads.map(name=>'DOMAIN,'+name+',REJECT'))
    core=spawn(path.join(root,'mihomo.exe'),['-d',sandbox,'-f','-'],{windowsHide:true,stdio:['pipe','ignore','ignore']})
    core.stdin.end(JSON.stringify(cfg))
    const request = (url, options={})=>fetch(base+url,{headers:{Authorization:'Bearer '+key},signal:AbortSignal.timeout(2000),...options})
    observe=async()=>(await request('/connections')).json()
    for(let i=0;i<80;i++){
      assert.equal(core.exitCode,null)
      if(await request('/version').then(r=>r.ok).catch(()=>false))break
      await wait(80)
    }
    assert.equal((await request('/proxies',{headers:{}})).status,401)
    const {proxies} = await (await request('/proxies')).json()
    for(const id of [vpn,first,ai,clientGroup.name]) assert.ok(!proxies[id].hidden && proxies[id].all.length)
    assert.deepEqual(proxies[clientGroup.name].all,[fake.name])
    const ui=await (await request('/ui/',{headers:{}})).text()
    assert.ok(ui.includes('zashboard') && !ui.includes('panel-profile'))
    for (const [,asset] of ui.matchAll(/(?:href|src)="\.\/(assets\/[^"]+)"/g)) assert.equal((await request('/ui/'+asset)).status,200)
    const {providers} = await (await request('/providers/rules')).json()
    for(const id of Object.keys(c['rule-providers']))assert.ok(providers[id].ruleCount>0)
    const choose=async (name,target)=>assert.equal((await request('/proxies/'+encodeURIComponent(name),{method:'PUT',body:JSON.stringify({name:target})})).status,204)
    async function probe(domain,expected,dstPort=443,payload='ping') {
      seen.length=0
      const s=net.connect(mixed,host)
      s.setTimeout(6000,()=>s.destroy(new Error('timeout')))
      const dest=domain+':'+dstPort
      s.write('CONNECT '+dest+' HTTP/1.1\r\nHost: '+dest+'\r\n\r\n')
      let data='', sent=false
      try {for await (const b of s) {data+=b.toString();if(!sent && data.includes('\r\n\r\n')){sent=true;s.write(payload)}if(data.endsWith('ISP')||data.endsWith('VPN'))break}}
      catch(e){if(expected!=='blocked' || e.code!=='ECONNRESET')throw e}
      const target=(cfg.hosts[domain]||domain)+':'+dstPort
      if (expected!=='blocked' && !data.endsWith(expected))console.log('Unexpected mock response',domain,seen,data.length)
      if (expected==='DIRECT') {
        assert.ok(data.endsWith('DIRECT') && !seen.length,domain+' did not reach the local direct test server')
      } else if(expected==='blocked'){
        assert.ok(!/VPN|ISP/.test(data) && seen.length && seen.every(d=>d==='192.0.2.1:1080'))
      } else {
        assert.ok(data.endsWith(expected),domain+' did not reach '+expected)
        assert.deepEqual(seen,expected==='ISP'?['192.0.2.1:1080',target]:[target])
      }
    }
    for (const name of directHosts) await probe(name,'DIRECT',directPort)
    for (const name of downloads) await probe(name,'VPN')
    await probe('steamcommunity.com.example.org','VPN')
    for(const domain of ['chatgpt.com','api.openai.com','claude.ai','gemini.google.com','chatgpt.com.example.org'])await probe(domain,domain.endsWith('.org')?'VPN':'ISP')
    const ledger=new (require('./stats.cjs').TrafficLedger)(cfg.proxies)
    ledger.sample(snapshot)
    const route=ledger.report().domains.find(d=>d.host==='chatgpt.com').routes[0]
    assert.deepEqual([route.kind,route.vpn,route.exit],['二跳（推断）','mock-vpn','ISP'])
    for(const domain of ['downloads.chatgpt.com','desktop-release.openai.com','downloads.claude.ai','cdn.hf.co','cdn.ea.com','ftp.us.debian.org'])await probe(domain,'VPN')
    await choose('OpenAI / ChatGPT',vpn)
    await probe('chatgpt.com','VPN')
    await probe('gemini.google.com','ISP')
    await choose('OpenAI / ChatGPT',ai)
    await choose(ai,vpn)
    // The Host header selects ISP while SOCKS5 still receives the original IP.
    await probe('192.0.2.25','ISP',80,'GET / HTTP/1.1\r\nHost: ippure.com\r\n\r\n')
    await probe('ippure.com','ISP')
    await probe('www.ippure.com','ISP')
    await probe('chatgpt.com','VPN')
    await choose(ai,'ISP')
    blocked=true
    await probe('ippure.com','blocked')
    await probe('chatgpt.com','blocked')
    await probe('downloads.chatgpt.com','VPN')
    console.log('PASS: import, egress settings, dashboard, auth, sniffed domain routing, AI, downloads, service selection and ISP outage')
  } finally {
    if(core && core.exitCode===null && !core.signalCode){const done=once(core,'close');core.kill();await done}
    vpnMock.close()
    localDirect.close()
    if(path.dirname(sandbox)===root && /^check-[a-zA-Z0-9_-]{6}$/.test(path.basename(sandbox)))fs.rmSync(sandbox,{recursive:true})
  }
}
test().catch(e=>{console.error(e.name,e.code,e.stack?.split('\n').filter(x=>x.includes('check.cjs:')).slice(0,2), e.code==='ERR_ASSERTION'?e.message.slice(0,120):'');process.exitCode=1})
