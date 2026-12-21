'use strict'

const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const { spawn } = require('node:child_process')

const root = path.dirname(__dirname)
const privateDir = path.join(root, 'private')
assert.equal(fs.existsSync(privateDir), false, 'control-check requires a clean checkout without private/')
const control = path.join(__dirname, 'control.cjs')
const port = 19192
// Feed the real rule checker local fixtures. No GitHub or system-proxy changes.
const offline = `
  require('node:https').get = (url, options, reply) => {
    const bytes = require('node:fs').readFileSync('rules/' + require('node:path').basename(url.pathname))
    const data = require('node:fs').existsSync('private/changed') ? Buffer.concat([bytes, Buffer.from('# changed')]) : bytes
    const stream = require('node:stream').Readable.from([data])
    stream.statusCode = options.headers.Authorization ? 403 : 200
    reply(stream)
    return stream
  }
  require(process.argv[1])
`
const child = spawn(process.execPath, ['-e', offline, control], { cwd: root, env: { ...process.env, MIHOMO_HELPER_PORT: String(port) }, stdio: 'ignore' })

async function request(pathname, tokenValue) {
  const headers = tokenValue ? { 'X-Mihomo-Control-Token': tokenValue } : {}
  const response = await fetch(`http://127.0.0.1:${port}${pathname}`, { headers })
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
    const same = await request('/api/rules/check', token)
    assert.deepEqual(same.body, {changed:[],updateAvailable:false})
    fs.writeFileSync(path.join(privateDir, 'changed'), '')
    const changed = await request('/api/rules/check', token)
    assert.equal(changed.body.changed.length, 3)
    assert.ok(changed.body.updateAvailable && changed.body.checkId)
    console.log('PASS: local authentication, masked profile state, manual rule content checks')
  } finally {
    child.kill()
    await new Promise(resolve => setTimeout(resolve, 100))
    fs.rmSync(privateDir, { recursive: true, force: true })
  }
})().catch(error => { console.error(error); process.exitCode = 1 })
