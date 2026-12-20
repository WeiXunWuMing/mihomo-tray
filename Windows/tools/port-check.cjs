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
for (const group of config['proxy-groups']) group.proxies = ['mock']
fs.writeFileSync(configFile, yaml.stringify(config))
const child = spawn(process.execPath, [control], { cwd: root, env: { ...process.env, MIHOMO_HELPER_PORT: String(port) }, stdio: 'ignore' })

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
    const changed = await request('/api/network', { method: 'POST', body: JSON.stringify({ port: 7891, allowLan: false, tun: false }) })
    assert.equal(changed.status, 200)
    assert.equal(changed.body.network.port, 7891)
    assert.match(fs.readFileSync(configFile, 'utf8'), /mixed-port: 7891/)
    console.log('PASS: configurable mixed-port and network state')
  } finally {
    child.kill()
    await new Promise(resolve => setTimeout(resolve, 100))
    fs.rmSync(privateDir, { recursive: true, force: true })
  }
})().catch(error => { console.error(error); process.exitCode = 1 })
