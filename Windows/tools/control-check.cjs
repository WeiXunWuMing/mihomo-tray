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
const child = spawn(process.execPath, [control], { cwd: root, env: { ...process.env, MIHOMO_HELPER_PORT: String(port) }, stdio: 'ignore' })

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
    console.log('PASS: control bridge loopback auth and read-only state')
  } finally {
    child.kill()
    await new Promise(resolve => setTimeout(resolve, 100))
    fs.rmSync(privateDir, { recursive: true, force: true })
  }
})().catch(error => { console.error(error); process.exitCode = 1 })
