'use strict'

const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const { spawn } = require('node:child_process')
const yaml = require('yaml')

const root = path.dirname(__dirname)
const privateDir = path.join(root, 'private')
const configFile = path.join(privateDir, 'config.yaml')
const control = path.join(__dirname, 'control.cjs')
const port = 19193
assert.equal(fs.existsSync(privateDir), false, 'port-check requires a clean checkout without private/')
fs.mkdirSync(privateDir)
const config = yaml.parse(fs.readFileSync(path.join(__dirname, 'template.yaml'), 'utf8'))
config.proxies = [{ name: 'mock', type: 'http', server: '127.0.0.1', port: 1 }]
config['allow-lan']=true
config['bind-address']='192.0.2.123'
Object.assign(config.tun,{enable:true,'auto-route':false,'auto-detect-interface':false})
for (const group of config['proxy-groups']) group.proxies = ['mock']
const original='# local\n'+yaml.stringify(config).replace('mixed-port: 17901','mixed-port: 17901 # port')
fs.writeFileSync(configFile, original)
const child = spawn(process.execPath, ['-e','global.fetch=async()=>({ok:false});require(process.argv[1])',control], { cwd: root, env: { ...process.env, MIHOMO_HELPER_PORT: String(port) }, stdio: 'ignore' })

async function request(pathname, options = {}) {
  const token = fs.readFileSync(path.join(privateDir, 'control.token'), 'utf8').trim()
  const response = await fetch(`http://127.0.0.1:${port}${pathname}`, { ...options, headers: { 'Content-Type': 'application/json', 'X-Mihomo-Control-Token': token, ...(options.headers || {}) } })
  return { status: response.status, body: await response.json() }
}

;(async () => {
  try {
    for (let i = 0; i < 30 && !fs.existsSync(path.join(privateDir, 'control.token')); i++) await new Promise(resolve => setTimeout(resolve, 100))
    const initial = await request('/api/network')
    assert.equal(initial.status, 200)
    assert.equal(initial.body.port, 17901)
    const draft=(await request('/api/config')).body
    const save=payload=>request('/api/config',{method:'POST',body:JSON.stringify(payload)})
    assert.match((await save({...draft,content:original.replace(/^mixed-port:.*$/m,'')})).body.error,/端口/)
    for(const reserved of [19091,19092,port]){
      for (const [endpoint,payload] of [['network',{port:reserved}],['config',{...draft,content:original.replace('17901',String(reserved))}]]) {
        const denied=await request('/api/'+endpoint,{method:'POST',body:JSON.stringify(payload)})
        assert.equal(denied.status,400)
        assert.match(denied.body.error,/保留/)
        assert.equal(fs.readFileSync(configFile,'utf8'),original)
      }
    }
    const changed = await request('/api/network', { method: 'POST', body: JSON.stringify({ port: 7891, allowLan:true,tun:true }) })
    assert.equal(changed.status, 200)
    assert.equal(changed.body.network.port, 7891)
    assert.deepEqual(changed.body.network,{...initial.body,port:7891})
    assert.match((await save(draft)).body.error,/重新读取/)
    const current=(await request('/api/config')).body
    assert.match((await save({content:current.content})).body.error,/重新读取/)
    const saved=await save({...current,content:current.content+'# edit\n'})
    assert.equal(saved.status,200)
    assert.notEqual(saved.body.revision,current.revision)
    assert.equal(saved.body.revision,(await request('/api/config')).body.revision)
    assert.match(fs.readFileSync(configFile, 'utf8'), /# local[\s\S]*mixed-port: 7891 # port/)
    console.log('PASS: configurable mixed-port and network state')
  } finally {
    child.kill()
    await new Promise(resolve => setTimeout(resolve, 100))
    fs.rmSync(privateDir, { recursive: true, force: true })
  }
})().catch(error => { console.error(error); process.exitCode = 1 })
