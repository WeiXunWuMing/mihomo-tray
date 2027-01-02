'use strict'

const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const { spawn } = require('node:child_process')
const yaml = require('yaml')
const { mergeRoutes } = require('./routes.cjs')
const { importNodes, setExit } = require('./import.cjs')

const root = path.dirname(__dirname)
const privateDir = path.join(root, 'private')
assert.equal(fs.existsSync(privateDir), false, 'control-check requires a clean checkout without private/')
const control = path.join(__dirname, 'control.cjs')
const port = 19192
// Feed the real rule checker local fixtures. No GitHub or system-proxy changes.
const offline = `
  global.fetch=async()=>({ok:false})
  const fs = require('node:fs')
  const cp = require('node:child_process')
  const spawn = cp.spawn
  cp.spawn = (cmd,args,opts)=>args[0]==='-t' && fs.existsSync('private/early') ?
    spawn(process.execPath,['-e','console.error("validator failed early"); process.exitCode=1'],opts) : spawn(cmd,args,opts)
  const crypto = require('node:crypto')
  const {publicKey,privateKey} = crypto.generateKeyPairSync('ed25519')
  const routes=require('./tools/routes.cjs'), updates=require('./tools/updates.cjs')
  const verify=updates.verifyRules
  updates.verifyRules=(bytes,remote)=>verify(bytes,remote,publicKey)
  const read=name=>{
    const file = (name.endsWith('.yaml') ? 'private/' : 'rules/') + name
    if (!fs.existsSync(file)) return null
    const bytes=fs.readFileSync(file)
    return name.endsWith('.txt') && fs.existsSync('private/changed') ? Buffer.concat([bytes, Buffer.from('# changed')]) : bytes
  }
  let serial=4
  require('node:https').get = (url, options, reply) => {
    if(options.headers['Cache-Control']!=='no-cache') throw Error('missing revalidation')
    const name = require('node:path').basename(url.pathname)
    let data=read(name)
    if(name==='manifest.json') {
      const payload=routes.manifest(Object.fromEntries(routes.ruleFiles.map(n=>[n,read(n)])))
      const signature=crypto.sign(null,Buffer.from(payload),privateKey).toString('base64')
      const mode=fs.existsSync('private/replay') && fs.readFileSync('private/replay','utf8')
      const rev=mode==='older'?1:['conflict','bypass-conflict','same'].includes(mode)?serial:++serial
      const sequenceSignature=crypto.sign(null,updates.ruleSequence(rev,payload),privateKey).toString('base64')
      const {proxyBypass}=JSON.parse(read(routes.bypassFile))
      if (mode==='bypass-conflict') proxyBypass.push('conflict.example')
      const bypassSignature=crypto.sign(null,updates.bypassSequence(rev,payload,proxyBypass),privateKey).toString('base64')
      const signed={payload,signature,rev,sequenceSignature}
      if (mode!=='strip' && rev>4) Object.assign(signed,{proxyBypass,bypassSignature})
      if (mode==='tamper') proxyBypass.push('injected.example')
      data=Buffer.from(JSON.stringify(mode==='unsigned'?{payload,signature}:signed))
    }
    if(fs.existsSync('private/tamper') && fs.readFileSync('private/tamper','utf8')===name)
      data=Buffer.concat([data||Buffer.alloc(0),Buffer.from('# modified')])
    const stream = require('node:stream').Readable.from(data ? [data] : [])
    stream.statusCode = options.headers.Authorization ? 403 : data ? 200 : 404
    reply(stream)
    return stream
  }
  require(process.argv[1])
`
const child = spawn(process.execPath, ['-e', offline, control], { cwd: root, env: { ...process.env, MIHOMO_HELPER_PORT: String(port) }, stdio: 'ignore' })

async function request(pathname, tokenValue, checkId) {
  const headers = tokenValue ? { 'X-Mihomo-Control-Token': tokenValue } : {}
  const options = checkId ? {method:'POST', body:JSON.stringify(typeof checkId==='object'?checkId:{checkId})} : {}
  const response = await fetch(`http://127.0.0.1:${port}${pathname}`, { headers, ...options })
  return { status: response.status, body: await response.json() }
}

;(async () => {
  try {
    let token = ''
    for (let i = 0; i < 30; i++) {
      await new Promise(resolve => setTimeout(resolve, 100))
      const tokenFile = path.join(privateDir, 'control.token')
      if (fs.existsSync(tokenFile)) { token = fs.readFileSync(tokenFile, 'utf8').trim(); break }
    }
    assert.match(token, /^[a-f0-9]{64}$/)
    assert.equal((await request('/api/state')).status, 401)
    const state = await request('/api/state', token)
    assert.equal(state.status, 200)
    assert.equal(state.body.configured, false)
    assert.equal(state.body.routeUpdates,true)
    assert.equal(state.body.updates.auto,false)
    assert.equal(state.body.updates.id,undefined)
    assert.equal((await request('/api/update/install', token,'no-check')).status,400)
    assert.equal((await request('/api/update/check', token)).status,400)
    assert.equal((await request('/api/state', token)).body.updates.id,undefined)
    assert.equal(typeof state.body.engineRunning, 'boolean')
    assert.equal('systemProxy' in state.body, false)
    assert.equal((await request('/api/config', token)).body.content, '')
    const file = path.join(privateDir, 'config.yaml')
    const bootstrap=require('node:child_process').spawnSync(process.execPath,['tools/import.cjs','bootstrap'],
      {cwd:root,input:'',windowsHide:true})
    assert.equal(bootstrap.status,0,bootstrap.stderr.toString())
    const initialConfig=yaml.parse(fs.readFileSync(file,'utf8'))
    assert.equal(initialConfig['proxy-groups'].filter(g=>g.proxies.includes('DIRECT')).length,2)
    importNodes(JSON.stringify({proxies:[{name:'test',type:'anytls',server:'192.0.2.8',password:'mock',port:443}]}),initialConfig)
    assert(!initialConfig['proxy-groups'].some(g=>g.proxies.includes('DIRECT')))
    const early=path.join(privateDir,'early')
    fs.writeFileSync(early,'')
    const {revision}=(await request('/api/config',token)).body
    const failure=await request('/api/config',token,{revision,content:'mixed-port: 17901\nproxies: []\n#'+'x'.repeat(2*1024*1024)})
    assert.match(failure.body.error,/validator failed early/)
    fs.unlinkSync(early)
    fs.writeFileSync(file, JSON.stringify({proxies:[{name:'ISP',type:'socks5',server:'example.com',port:8080,username:'private-user',password:'private-pass'}]}))
    const saved = (await request('/api/state', token)).body.saved
    assert.equal(saved.subscription.nodes, 0)
    assert.deepEqual(saved.egress.ISP, {configured:true,type:'socks5',server:'example.com',port:8080,hasUsername:true,hasPassword:true})
    fs.writeFileSync(file, 'proxies: []')
    fs.writeFileSync(path.join(privateDir, 'profile-state.json'), JSON.stringify({egress:saved.egress}))
    assert.deepEqual((await request('/api/state', token)).body.saved.egress, {})
    assert.equal((await request('/api/rules/token', token)).status, 404)
    fs.writeFileSync(path.join(privateDir, 'rules-state.json'), '{"revision":"outdated"}')
    const directFile = path.join(privateDir,'direct.yaml')
    const empty = {'direct.yaml':'rules: []'}
    fs.writeFileSync(directFile,empty['direct.yaml'])
    const ispFile=path.join(privateDir,'isp.yaml')
    const source='rules:\n  - DOMAIN-SUFFIX,ippure.com,ISP\n  - DOMAIN-SUFFIX,ippure.com,REJECT'
    fs.writeFileSync(ispFile, source)
    const same = await request('/api/rules/check', token)
    assert.deepEqual(same.body, {changed:[],skipped:['ISP'],updateAvailable:false})
    const replay=path.join(privateDir,'replay')
    const settingsFile=path.join(privateDir,'control-settings.json')
    const settings=JSON.parse(fs.readFileSync(settingsFile))
    delete settings.ruleVersion.bypassDigest
    fs.writeFileSync(settingsFile,JSON.stringify(settings))
    fs.writeFileSync(replay,'same')
    assert.equal((await request('/api/rules/check',token)).status,200)
    fs.writeFileSync(replay,'bypass-conflict')
    assert.match((await request('/api/rules/check',token)).body.error,/版本/)
    fs.writeFileSync(path.join(privateDir, 'changed'), '')
    for(const mode of ['older','conflict','unsigned','strip','tamper']){
      fs.writeFileSync(replay,mode)
      const denied=await request('/api/rules/check',token)
      assert.equal(denied.status,400)
      assert.match(denied.body.error,['older','conflict'].includes(mode)?/版本/:/签名/)
    }
    fs.unlinkSync(replay)
    const {proxyBypass,bypassFile}=require('./routes.cjs')
    assert.deepEqual(proxyBypass({}),[])
    for (const host of ['*','*.com','example.org;*','<local>','http://example.org','*.test.invalid\n']) {
      assert.throws(()=>proxyBypass({proxyBypass:[host]}),/绕过列表/)
    }
    const bundled=path.join(root,'rules',bypassFile)
    assert.equal(JSON.parse(fs.readFileSync(bundled)).proxyBypass.includes('injected.example'),false)
    const changed = await request('/api/rules/check', token)
    assert.equal(changed.body.changed.length, 3)
    assert.ok(changed.body.updateAvailable && changed.body.checkId)
    fs.unlinkSync(path.join(privateDir, 'changed'))
    // Simulate an older installation without the newly bundled rules.
    const config=yaml.parse(mergeRoutes(fs.readFileSync(path.join(__dirname,'template.yaml'),'utf8'),empty).content)
    config.proxies=[]
    importNodes(JSON.stringify({proxies:[{name:'test',type:'anytls',server:'192.0.2.8',password:'mock',port:443}]}),config)
    for (const name of ['ISP','住宅']) setExit(config,{name,type:'socks5',server:'192.0.2.9',port:1080})
    const before='# local comment\n'+yaml.stringify(config)
    fs.writeFileSync(file,before)
    const check=async()=>request('/api/rules/check',token)
    const apply=async id=>request('/api/rules/update',token,id)
    const initial=(await check()).body
    assert.deepEqual(initial.changed,['ippure.com → ISP'])
    const tamper=path.join(privateDir,'tamper')
    for (const target of ['manifest.json','non_ip-download.txt','direct.yaml','isp.yaml','ai.yaml']) {
      fs.writeFileSync(tamper,target)
      const invalid=await check()
      assert.equal(invalid.status,400)
      assert.match(invalid.body.error,/签名/)
    }
    fs.unlinkSync(tamper)
    assert.equal((await apply(initial.checkId)).status,400)
    const fresh=(await check()).body
    assert.equal(fs.readFileSync(file,'utf8'),before)
    fs.appendFileSync(file,'# user edit\n')
    assert.equal((await apply(fresh.checkId)).status,400)
    assert.ok(fs.readFileSync(file,'utf8').endsWith('# user edit\n'))
    fs.writeFileSync(ispFile,source.replace(',ISP',',DIRECT'))
    assert.equal((await check()).status,400)
    fs.writeFileSync(ispFile,source)
    const pending=(await check()).body
    fs.writeFileSync(ispFile,source.replaceAll('ippure.com','other.example'))
    assert.equal((await apply(pending.checkId)).status,200)
    assert.equal((await apply(pending.checkId)).status,400)
    const after=fs.readFileSync(file,'utf8')
    assert.ok(after.includes('# local comment') && after.includes('# user edit'))
    const rules=yaml.parse(after).rules
    assert.equal(rules.indexOf('RULE-SET,kit-isp,ISP'),rules.indexOf('RULE-SET,game-download,REJECT')+1)
    assert.deepEqual(rules.filter(line=>!line.includes('kit-isp')),config.rules)
    assert.deepEqual((await check()).body.changed,['other.example → ISP'])
    fs.writeFileSync(ispFile,source)
    assert.equal((await check()).body.updateAvailable,false)
    const lines = ['GEOSITE,steam,DIRECT','DOMAIN,steamdeck-images.steamos.cloud,DIRECT']
    const bytes = yaml.stringify({rules:lines})
    const remote = {'direct.yaml':bytes}
    fs.unlinkSync(directFile)
    assert.equal((await check()).status,400)
    fs.writeFileSync(directFile,bytes)
    const preview = (await check()).body
    assert.match(preview.changed[0],/steam.*DIRECT/)
    assert.equal(fs.readFileSync(file,'utf8'),after)
    fs.writeFileSync(directFile,bytes+'  - DOMAIN-SUFFIX,counter-strike.net,DIRECT\n')
    assert.equal((await apply(preview.checkId)).status,200)
    const installed = fs.readFileSync(file,'utf8')
    const expected = yaml.parse(after)
    const direct = [...lines,'DOMAIN,us.download.nvidia.com,DIRECT','DOMAIN-SUFFIX,download.windowsupdate.com,DIRECT',
      'DOMAIN-SUFFIX,prod.do.dsp.mp.microsoft.com,DIRECT']
    expected.rules.splice(expected.rules.indexOf('RULE-SET,download,📥 下载节点'),0,...direct)
    const actual = yaml.parse(installed)
    assert.equal(actual['x-kit-direct'].count,direct.length)
    const legacy = {...actual,'x-kit-steam':actual['x-kit-direct'].hash}
    delete legacy['x-kit-direct']
    delete actual['x-kit-direct']
    assert.deepEqual(actual,expected)
    assert.deepEqual(mergeRoutes(yaml.stringify(legacy),remote).changed,[])
    const revise = (await check()).body
    assert.match(revise.changed[0],/counter-strike.net.*DIRECT/)
    assert.equal((await apply(revise.checkId)).status,200)
    assert.equal((await check()).body.updateAvailable,false)
    const upgraded = mergeRoutes(yaml.stringify(legacy),{'direct.yaml':fs.readFileSync(directFile)})
    assert.deepEqual(yaml.parse(upgraded.content),yaml.parse(fs.readFileSync(file,'utf8')))
    const manualLegacy = structuredClone(legacy)
    manualLegacy.rules.unshift(lines[0])
    const migrated = yaml.parse(mergeRoutes(yaml.stringify(manualLegacy),remote).content)
    assert.equal(migrated.rules[0],lines[0])
    assert.equal(migrated.rules.filter(line=>line===lines[0]).length,1)
    assert.equal(migrated['x-kit-steam'],undefined)
    assert.equal(migrated['x-kit-direct'].count,direct.length-1)
    for (const bad of ['MATCH,DIRECT','DOMAIN-SUFFIX,chatgpt.com,DIRECT','DOMAIN,steamstatic.com,ISP',
      'DOMAIN-SUFFIX,akamaihd.net,DIRECT','DOMAIN,steamstatic.com.example.org,DIRECT','DOMAIN-SUFFIX,nvidia.com,DIRECT']) {
      assert.throws(()=>mergeRoutes(after,{'direct.yaml':bytes+'  - '+bad+'\n'}),/direct.yaml/)
    }
    assert.throws(()=>mergeRoutes(installed.replace('steamdeck-images','edited'),remote),/手动修改/)
    assert.throws(()=>mergeRoutes(yaml.stringify(legacy).replace('steamdeck-images','edited'),remote),/手动修改/)
    assert.throws(()=>mergeRoutes(after.replace('RULE-SET,download,📥 下载节点','MATCH,REJECT'),remote),/下载规则位置/)
    const manual = yaml.parse(after)
    manual.rules.unshift(lines[0])
    const dedup = mergeRoutes(yaml.stringify(manual),remote)
    assert.equal(yaml.parse(dedup.content).rules.filter(r=>r===lines[0]).length,1)
    assert.deepEqual(yaml.parse(mergeRoutes(dedup.content,empty).content),manual)
    fs.writeFileSync(directFile,empty['direct.yaml'])
    assert.equal((await apply((await check()).body.checkId)).status,200)
    assert.deepEqual(yaml.parse(fs.readFileSync(file,'utf8')),yaml.parse(after))
    const more={'residential.yaml':source.replaceAll('ippure.com','home.example').replace(',ISP',',住宅'),
      'ai.yaml':source.replaceAll('ippure.com','ai.example').replace(',ISP',',🤖 AI 链路')}
    const combined=mergeRoutes(after,more)
    assert.deepEqual(combined.changed,['home.example → 住宅','ai.example → 🤖 AI 链路'])
    assert.deepEqual(mergeRoutes(combined.content,more).changed,[])
    assert.deepEqual(yaml.parse(mergeRoutes(combined.content,{'isp.yaml':'rules: []'}).content).rules,
      yaml.parse(combined.content).rules.filter(line=>!line.includes('kit-isp')))
    const invalid=before.replace('MATCH,REJECT','MATCH,missing-proxy')
    fs.writeFileSync(file,invalid)
    const download=path.join(root,'rules','domainset-download.txt')
    const original=fs.readFileSync(download)
    fs.writeFileSync(path.join(privateDir,'changed'),'')
    assert.equal((await apply((await check()).body.checkId)).status,400)
    assert.equal(fs.readFileSync(file,'utf8'),invalid)
    assert.deepEqual(fs.readFileSync(download),original)
    console.log('PASS: masked profiles, ordinary rule updates, R14 migration, removal, ISP, residential, AI, drift, validation and rollback')
  } finally {
    child.kill()
    await new Promise(resolve => setTimeout(resolve, 100))
    fs.rmSync(privateDir, { recursive: true, force: true })
  }
})().catch(error => { console.error(error); process.exitCode = 1 })
