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
  require('node:https').get = (url, options, reply) => {
    const fs = require('node:fs')
    const name = require('node:path').basename(url.pathname)
    const file = (name.endsWith('.yaml') ? 'private/' : 'rules/') + name
    const bytes = fs.existsSync(file) ? fs.readFileSync(file) : Buffer.alloc(0)
    const data = name.endsWith('.txt') && fs.existsSync('private/changed') ? Buffer.concat([bytes, Buffer.from('# changed')]) : bytes
    const stream = require('node:stream').Readable.from([data])
    stream.statusCode = options.headers.Authorization ? 403 : fs.existsSync(file) ? 200 : 404
    reply(stream)
    return stream
  }
  require(process.argv[1])
`
const child = spawn(process.execPath, ['-e', offline, control], { cwd: root, env: { ...process.env, MIHOMO_HELPER_PORT: String(port) }, stdio: 'ignore' })

async function request(pathname, tokenValue, checkId) {
  const headers = tokenValue ? { 'X-Mihomo-Control-Token': tokenValue } : {}
  const options = checkId ? {method:'POST', body:JSON.stringify({checkId})} : {}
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
    fs.writeFileSync(file, JSON.stringify({proxies:[{name:'ISP',type:'socks5',server:'example.com',port:8080,username:'private-user',password:'private-pass'}]}))
    const saved = (await request('/api/state', token)).body.saved
    assert.equal(saved.subscription.nodes, 0)
    assert.deepEqual(saved.egress.ISP, {configured:true,type:'socks5',server:'example.com',port:8080,hasUsername:true,hasPassword:true})
    fs.writeFileSync(file, 'proxies: []')
    fs.writeFileSync(path.join(privateDir, 'profile-state.json'), JSON.stringify({egress:saved.egress}))
    assert.deepEqual((await request('/api/state', token)).body.saved.egress, {})
    assert.equal((await request('/api/rules/token', token)).status, 404)
    fs.writeFileSync(path.join(privateDir, 'rules-state.json'), '{"revision":"outdated"}')
    const ispFile=path.join(privateDir,'isp.yaml')
    const source='rules:\n  - DOMAIN-SUFFIX,ippure.com,ISP\n  - DOMAIN-SUFFIX,ippure.com,REJECT'
    fs.writeFileSync(ispFile, source)
    const same = await request('/api/rules/check', token)
    assert.deepEqual(same.body, {changed:[],skipped:['ISP'],updateAvailable:false})
    fs.writeFileSync(path.join(privateDir, 'changed'), '')
    const changed = await request('/api/rules/check', token)
    assert.equal(changed.body.changed.length, 3)
    assert.ok(changed.body.updateAvailable && changed.body.checkId)
    fs.unlinkSync(path.join(privateDir, 'changed'))
    const config=yaml.parse(fs.readFileSync(path.join(__dirname,'template.yaml'),'utf8'))
    config.proxies=[]
    importNodes(JSON.stringify({proxies:[{name:'test',type:'anytls',server:'192.0.2.8',password:'mock',port:443}]}),config)
    for (const name of ['ISP','住宅']) setExit(config,{name,type:'socks5',server:'192.0.2.9',port:1080})
    const before='# local comment\n'+yaml.stringify(config)
    fs.writeFileSync(file,before)
    const check=async()=>request('/api/rules/check',token)
    const apply=async id=>request('/api/rules/update',token,id)
    const initial=(await check()).body
    assert.deepEqual(initial.changed,['ippure.com → ISP'])
    assert.equal(fs.readFileSync(file,'utf8'),before)
    fs.appendFileSync(file,'# user edit\n')
    assert.equal((await apply(initial.checkId)).status,400)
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
    const steamFile = path.join(privateDir,'steam.yaml')
    const steamCheck = () => request('/api/rules/check?steam=1',token)
    const steamLines = ['GEOSITE,steam,DIRECT','DOMAIN,steamdeck-images.steamos.cloud,DIRECT']
    const steamBytes = yaml.stringify({rules:steamLines})
    assert.equal((await steamCheck()).status,400)
    fs.writeFileSync(steamFile,steamBytes)
    assert.equal((await check()).body.updateAvailable,false)
    assert.equal((await request('/api/state',token)).body.saved.steamDirect,false)
    const preview = (await steamCheck()).body
    assert.match(preview.changed[0],/开启 Steam/)
    assert.equal(fs.readFileSync(file,'utf8'),after)
    fs.writeFileSync(steamFile,steamBytes+'  - DOMAIN-SUFFIX,counter-strike.net,DIRECT\n')
    assert.equal((await apply(preview.checkId)).body.result.steamDirect,true)
    assert.equal((await request('/api/state',token)).body.saved.steamDirect,true)
    const withSteam = fs.readFileSync(file,'utf8')
    const expected = yaml.parse(after)
    expected.rules.splice(expected.rules.indexOf('RULE-SET,download,📥 下载节点'),0,...steamLines)
    const actual = yaml.parse(withSteam)
    assert.ok(actual['x-kit-steam'])
    delete actual['x-kit-steam']
    assert.deepEqual(actual,expected)
    const revise = (await check()).body
    assert.match(revise.changed[0],/更新 Steam/)
    assert.equal((await apply(revise.checkId)).status,200)
    assert.equal((await check()).body.updateAvailable,false)
    for (const bad of ['MATCH,DIRECT','DOMAIN-SUFFIX,chatgpt.com,DIRECT','DOMAIN,steamstatic.com,ISP',
      'DOMAIN-SUFFIX,akamaihd.net,DIRECT','DOMAIN,steamstatic.com.example.org,DIRECT']) {
      assert.throws(()=>mergeRoutes(after,{'steam.yaml':steamBytes+'  - '+bad+'\n'},true),/steam.yaml/)
    }
    assert.throws(()=>mergeRoutes(withSteam.replace('steamdeck-images','edited'),{},false),/手动修改/)
    assert.throws(()=>mergeRoutes(after.replace('RULE-SET,download,📥 下载节点','MATCH,REJECT'),{'steam.yaml':steamBytes},true),/下载规则位置/)
    fs.unlinkSync(steamFile)
    const disable = (await request('/api/rules/check?steam=0',token)).body
    assert.equal((await apply(disable.checkId)).body.result.steamDirect,false)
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
    console.log('PASS: masked profiles, Steam opt-in, updates and removal, ISP, residential, AI, drift, validation and rollback')
  } finally {
    child.kill()
    await new Promise(resolve => setTimeout(resolve, 100))
    fs.rmSync(privateDir, { recursive: true, force: true })
  }
})().catch(error => { console.error(error); process.exitCode = 1 })
