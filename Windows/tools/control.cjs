'use strict'

// Local control bridge for the optional Zashboard quick-settings panel.
// It only binds to loopback and never exposes these endpoints to the LAN.
const fs = require('node:fs')
const path = require('node:path')
const http = require('node:http')
const crypto = require('node:crypto')
const { spawn, spawnSync } = require('node:child_process')
const yaml = require('yaml')

const root = path.dirname(__dirname)
const privateDir = path.join(root, 'private')
const configFile = path.join(privateDir, 'config.yaml')
const tokenFile = path.join(privateDir, 'control.token')
const githubTokenFile = path.join(privateDir, 'github.token')
const rulesStateFile = path.join(privateDir, 'rules-state.json')
const settingsFile = path.join(privateDir, 'control-settings.json')
const reportFile = path.join(root, 'reports', 'traffic-stats.json')
const importScript = path.join(__dirname, 'import.cjs')
const statsScript = path.join(__dirname, 'stats.cjs')
const rulesDir = path.join(root, 'rules')
const rulesBaselineFile = path.join(rulesDir, '.revision')
const profileStateFile = path.join(privateDir, 'profile-state.json')
const mihomo = path.join(root, 'mihomo.exe')
const node = process.execPath
const port = Number(process.env.MIHOMO_HELPER_PORT || 19092)
const maxBody = 4 * 1024 * 1024
const ruleFiles = ['domainset-download.txt', 'domainset-game-download.txt', 'non_ip-download.txt']
const ruleBase = 'https://raw.githubusercontent.com/WeiXunWuMing/mihomo-tray/main/Windows/rules/'
const githubRulesApi = 'https://api.github.com/repos/WeiXunWuMing/mihomo-tray/commits?path=Windows%2Frules&per_page=1'
let engine = null
let stats = null

function ensurePrivate() {
  fs.mkdirSync(privateDir, { recursive: true })
  if (!fs.existsSync(tokenFile)) fs.writeFileSync(tokenFile, crypto.randomBytes(32).toString('hex'), { flag: 'wx' })
}

function token() {
  ensurePrivate()
  return fs.readFileSync(tokenFile, 'utf8').trim()
}

function githubToken() {
  try { return fs.readFileSync(githubTokenFile, 'utf8').trim() } catch { return '' }
}

function saveGithubToken(value) {
  const next = String(value || '').trim()
  if (next.length > 256 || /[\r\n]/.test(next)) throw new Error('GitHub Token 格式无效')
  if (!next) { try { fs.unlinkSync(githubTokenFile) } catch {} }
  else fs.writeFileSync(githubTokenFile, `${next}\n`, { flag: 'w' })
  return Boolean(next)
}

function readRulesState() {
  try { return JSON.parse(fs.readFileSync(rulesStateFile, 'utf8')) } catch {}
  try { return { revision: fs.readFileSync(rulesBaselineFile, 'utf8').trim(), source: 'package' } } catch { return {} }
}

function saveProfileState(value) {
  const temp = `${profileStateFile}.${process.pid}.tmp`
  fs.writeFileSync(temp, `${JSON.stringify(value, null, 2)}\n`)
  fs.renameSync(temp, profileStateFile)
}

function readProfileState() {
  try { return JSON.parse(fs.readFileSync(profileStateFile, 'utf8')) } catch { return {} }
}

function saveRulesState(revision) {
  const temp = `${rulesStateFile}.${process.pid}.tmp`
  fs.writeFileSync(temp, `${JSON.stringify({ revision, updatedAt: new Date().toISOString() }, null, 2)}\n`)
  fs.renameSync(temp, rulesStateFile)
}

function loadSettings() {
  try { return JSON.parse(fs.readFileSync(settingsFile, 'utf8')) } catch { return {} }
}

function saveSettings(settings) {
  const temp = `${settingsFile}.${process.pid}.tmp`
  fs.writeFileSync(temp, `${JSON.stringify(settings, null, 2)}\n`)
  fs.renameSync(temp, settingsFile)
}

function readSecret() {
  if (!fs.existsSync(configFile)) return ''
  return /^secret:\s*([^\s#]+)\s*$/mi.exec(fs.readFileSync(configFile, 'utf8'))?.[1] || ''
}

async function controllerAlive() {
  const secret = readSecret()
  if (!secret) return false
  const controller = new AbortController()
  const timer = setTimeout(() => controller.abort(), 900)
  try {
    const response = await fetch('http://127.0.0.1:19091/version', {
      headers: { Authorization: `Bearer ${secret}` }, signal: controller.signal
    })
    return response.ok
  } catch { return false } finally { clearTimeout(timer) }
}

function sendJson(response, status, data) {
  const body = JSON.stringify(data)
  response.writeHead(status, {
    'Content-Type': 'application/json; charset=utf-8',
    'Content-Length': Buffer.byteLength(body),
    'Access-Control-Allow-Origin': 'http://127.0.0.1:19091',
    'Access-Control-Allow-Headers': 'Content-Type, X-Mihomo-Control-Token'
  })
  response.end(body)
}

function readBody(request) {
  return new Promise((resolve, reject) => {
    let size = 0
    const chunks = []
    request.on('data', chunk => {
      size += chunk.length
      if (size > maxBody) { request.destroy(); reject(new Error('请求内容超过 4 MiB')) } else chunks.push(chunk)
    })
    request.on('end', () => resolve(Buffer.concat(chunks).toString('utf8')))
    request.on('error', reject)
  })
}

function run(command, args, input = '', timeout = 30000) {
  return new Promise((resolve, reject) => {
    const child = spawn(command, args, { cwd: root, windowsHide: true })
    const out = [], err = []
    const timer = setTimeout(() => { child.kill(); reject(new Error('操作超时')) }, timeout)
    child.stdout.on('data', value => out.push(value))
    child.stderr.on('data', value => err.push(value))
    child.on('error', error => { clearTimeout(timer); reject(error) })
    child.on('close', code => {
      clearTimeout(timer)
      resolve({ code: code ?? 1, stdout: Buffer.concat(out).toString('utf8'), stderr: Buffer.concat(err).toString('utf8') })
    })
    if (input) child.stdin.end(input); else child.stdin.end()
  })
}

async function requireStopped() {
  if (await controllerAlive()) throw new Error('请先关闭代理服务，再修改订阅或配置')
}

async function writeConfig(content) {
  if (typeof content !== 'string' || Buffer.byteLength(content, 'utf8') > maxBody) throw new Error('配置内容超过 4 MiB')
  await requireStopped()
  const result = await run(mihomo, ['-t', '-d', root, '-f', '-'], content, 20000)
  if (result.code !== 0) throw new Error(`内核校验失败：${(result.stderr || result.stdout).trim().slice(-500)}`)
  const temp = path.join(privateDir, `config-${crypto.randomUUID()}.tmp`)
  fs.writeFileSync(temp, content, { flag: 'wx' })
  fs.renameSync(temp, configFile)
}

async function runImport(mode, kind, data, allowHttp = false) {
  await requireStopped()
  if (!['file', 'https', 'http'].includes(mode) || !['normal', 'wms'].includes(kind)) throw new Error('导入参数无效')
  if (mode === 'http' && !allowHttp) throw new Error('HTTP 订阅需要明确确认风险')
  const args = [importScript, mode, kind]
  if (allowHttp) args.push('--allow-http')
  const result = await run(node, args, data, 30000)
  if (result.code !== 0) throw new Error((result.stderr || result.stdout || '导入失败').trim().slice(-800))
  saveProfileState({ ...readProfileState(), subscription: { kind, mode, savedAt: new Date().toISOString() } })
  return result.stdout.trim()
}
async function saveEgress(value) {
  await requireStopped()
  if (!value || !['ISP', '住宅'].includes(value.name)) throw new Error('代理服务商名称无效')
  const result = await run(node, [importScript, 'exit'], JSON.stringify(value), 20000)
  if (result.code !== 0) throw new Error((result.stderr || result.stdout || '代理保存失败').trim().slice(-800))
  const c = yaml.parse(fs.readFileSync(configFile, 'utf8')) || {}
  const found = (c.proxies || []).find(item => item && item.name === value.name)
  const profile = readProfileState()
  profile.egress = { ...(profile.egress || {}), [value.name]: found ? { type: found.type, server: found.server, port: found.port, savedAt: new Date().toISOString() } : null }
  saveProfileState(profile)
  return result.stdout.trim()
}

function readNetwork() {
  if (!fs.existsSync(configFile)) return { port: 17901, allowLan: false, bindAddress: '127.0.0.1', tun: false, autoRoute: false, autoDetectInterface: false }
  const c = yaml.parse(fs.readFileSync(configFile, 'utf8')) || {}
  const port = Number(c['mixed-port'])
  return {
    port: Number.isInteger(port) && port >= 1 && port <= 65535 ? port : 17901,
    allowLan: c['allow-lan'] === true,
    bindAddress: c['bind-address'] || '127.0.0.1',
    tun: c.tun?.enable === true,
    autoRoute: c.tun?.['auto-route'] === true,
    autoDetectInterface: c.tun?.['auto-detect-interface'] === true
  }
}

function savedProfiles() {
  if (!fs.existsSync(configFile)) return { subscription: null, egress: {}, aiDefault: [] }
  const c = yaml.parse(fs.readFileSync(configFile, 'utf8')) || {}
  const profile = readProfileState()
  const egress = {}
  for (const name of ['ISP', '\u4f4f\u5b85']) {
    const item = (c.proxies || []).find(value => value && value.name === name)
    if (item && item.server && Number.isInteger(Number(item.port))) egress[name] = { type: item.type || 'unknown', server: item.server, port: Number(item.port), configured: true }
    else if (profile.egress?.[name]) egress[name] = { ...profile.egress[name], configured: true }
  }
  const nodes = (c.proxies || []).filter(item => item && item.name && !['ISP', '\u4f4f\u5b85'].includes(item.name)).length
  const aiGroup = (c['proxy-groups'] || []).find(group => typeof group?.name === 'string' && /AI/.test(group.name) && Array.isArray(group.proxies) && group.proxies.some(value => ['ISP', '\u4f4f\u5b85'].includes(value)))
  const aiDefault = Array.isArray(aiGroup?.proxies) ? aiGroup.proxies.filter(value => ['ISP', '\u4f4f\u5b85'].includes(value)) : []
  return { subscription: { ...(profile.subscription || { kind: 'saved-config', savedAt: null }), nodes }, egress, aiDefault }
}

async function saveNetwork(value) {
  await requireStopped()
  const c = yaml.parse(fs.readFileSync(configFile, 'utf8')) || {}
  const port = value?.port === undefined ? readNetwork().port : Number(value.port)
  if (!Number.isInteger(port) || port < 1 || port > 65535) throw new Error('代理端口必须是 1 到 65535 之间的整数')
  const allowLan = value?.allowLan === true
  const tun = value?.tun === true
  c['mixed-port'] = port
  c['allow-lan'] = allowLan
  c['bind-address'] = allowLan ? '0.0.0.0' : '127.0.0.1'
  c.tun = { ...(c.tun || {}), enable: tun, 'auto-route': tun, 'auto-detect-interface': tun }
  if (tun && !c.tun.stack) c.tun.stack = 'mixed'
  await writeConfig(yaml.stringify(c, { lineWidth: 0, aliasDuplicateObjects: false }))
  return readNetwork()
}

function fetchRule(address) {
  return new Promise((resolve, reject) => {
    const u = new URL(address)
    if (u.protocol !== 'https:' || u.hostname !== 'raw.githubusercontent.com') return reject(new Error('规则地址不受信任'))
    const headers = { Accept: 'text/plain', 'User-Agent': 'mihomo-tray-rules' }
    if (githubToken()) headers.Authorization = `Bearer ${githubToken()}`
    const req = require('node:https').get(u, { agent: false, rejectUnauthorized: true, headers, signal: AbortSignal.timeout(15000) }, response => {
      if (response.statusCode !== 200) { response.resume(); reject(new Error(`GitHub 规则返回 HTTP ${response.statusCode}${response.statusCode === 404 ? '。私有仓库请先保存 GitHub Token' : ''}`)); return }
      const chunks = []; let size = 0
      response.on('data', chunk => { size += chunk.length; if (size > 4 * 1024 * 1024) response.destroy(new Error('规则文件超过 4 MiB')); else chunks.push(chunk) })
      response.on('error', reject)
      response.on('end', () => resolve(Buffer.concat(chunks)))
    })
    req.on('error', reject)
  })
}

function fetchGitHubJson(address) {
  return new Promise((resolve, reject) => {
    const u = new URL(address)
    if (u.protocol !== 'https:' || u.hostname !== 'api.github.com') return reject(new Error('GitHub API 地址不受信任'))
    const headers = { Accept: 'application/vnd.github+json', 'User-Agent': 'mihomo-tray-rules' }
    if (githubToken()) headers.Authorization = `Bearer ${githubToken()}`
    const req = require('node:https').get(u, { agent: false, rejectUnauthorized: true, headers, signal: AbortSignal.timeout(15000) }, response => {
      if (response.statusCode !== 200) { response.resume(); reject(new Error(`GitHub 更新检查返回 HTTP ${response.statusCode}${response.statusCode === 404 ? '。私有仓库请先保存 GitHub Token' : ''}`)); return }
      const chunks = []; let size = 0
      response.on('data', chunk => { size += chunk.length; if (size > 512 * 1024) response.destroy(new Error('GitHub 更新信息过大')); else chunks.push(chunk) })
      response.on('error', reject)
      response.on('end', () => { try { resolve(JSON.parse(Buffer.concat(chunks).toString('utf8'))) } catch { reject(new Error('GitHub 更新信息格式无效')) } })
    })
    req.on('error', reject)
  })
}

async function latestRulesRevision() {
  const rows = await fetchGitHubJson(githubRulesApi)
  if (!Array.isArray(rows) || !rows[0]?.sha) throw new Error('GitHub 没有找到规则提交')
  return rows[0].sha
}

async function checkRules() {
  const remoteRevision = await latestRulesRevision()
  const localRevision = readRulesState().revision || ''
  return { remoteRevision, localRevision, updateAvailable: Boolean(localRevision) && remoteRevision !== localRevision, bootstrapAvailable: !localRevision }
}

async function updateRules() {
  await requireStopped()
  const remoteRevision = await latestRulesRevision()
  fs.mkdirSync(rulesDir, { recursive: true })
  const next = new Map()
  for (const name of ruleFiles) next.set(name, await fetchRule(`${ruleBase}${encodeURIComponent(name)}`))
  const old = new Map(ruleFiles.map(name => [name, fs.existsSync(path.join(rulesDir, name)) ? fs.readFileSync(path.join(rulesDir, name)) : null]))
  try {
    for (const [name, bytes] of next) {
      const target = path.join(rulesDir, name)
      const temp = `${target}.${process.pid}.tmp`
      fs.writeFileSync(temp, bytes, { flag: 'w' }); fs.renameSync(temp, target)
    }
    const result = await run(mihomo, ['-t', '-d', root, '-f', configFile], '', 20000)
    if (result.code !== 0) throw new Error(`规则校验失败：${(result.stderr || result.stdout).trim().slice(-500)}`)
  } catch (error) {
    for (const [name, bytes] of old) {
      const target = path.join(rulesDir, name)
      if (bytes) fs.writeFileSync(target, bytes)
      else { try { fs.unlinkSync(target) } catch {} }
    }
    throw error
  }
  saveRulesState(remoteRevision)
  return { files: ruleFiles.length, bytes: [...next.values()].reduce((sum, value) => sum + value.length, 0), revision: remoteRevision }
}

async function createShortcut() {
  const result = await run('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', path.join(__dirname, 'manage.ps1'), 'CreateShortcut'], '', 15000)
  if (result.code !== 0) throw new Error((result.stderr || result.stdout || '快捷方式创建失败').trim().slice(-500))
  return result.stdout.trim() || '已创建桌面快捷方式'
}

function reg(args) {
  const result = spawnSync('reg.exe', args, { windowsHide: true, encoding: 'utf8' })
  if (result.status !== 0) throw new Error((result.stderr || '注册表操作失败').trim())
  return result.stdout || ''
}

const internetKey = 'HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings'
function readReg(name) {
  const result = spawnSync('reg.exe', ['query', internetKey, '/v', name], { windowsHide: true, encoding: 'utf8' })
  if (result.status !== 0) return null
  const line = result.stdout.split(/\r?\n/).find(value => value.includes(` ${name} `))
  if (!line) return null
  const match = line.trim().match(new RegExp(`^${name}\\s+REG_\\w+\\s+(.*)$`, 'i'))
  return match?.[1]?.trim() || null
}

function setSystemProxy(enabled, settings) {
  if (enabled) {
    if (!settings.proxyBackup) settings.proxyBackup = {
      ProxyEnable: readReg('ProxyEnable'), ProxyServer: readReg('ProxyServer'), ProxyOverride: readReg('ProxyOverride')
    }
    reg(['add', internetKey, '/v', 'ProxyEnable', '/t', 'REG_DWORD', '/d', '1', '/f'])
    reg(['add', internetKey, '/v', 'ProxyServer', '/t', 'REG_SZ', '/d', `127.0.0.1:${readNetwork().port}`, '/f'])
    reg(['add', internetKey, '/v', 'ProxyOverride', '/t', 'REG_SZ', '/d', '<local>', '/f'])
    settings.systemProxyEnabled = true
  } else {
    const backup = settings.proxyBackup
    if (backup?.ProxyEnable !== null && backup?.ProxyEnable !== undefined) reg(['add', internetKey, '/v', 'ProxyEnable', '/t', 'REG_DWORD', '/d', backup.ProxyEnable, '/f'])
    else reg(['add', internetKey, '/v', 'ProxyEnable', '/t', 'REG_DWORD', '/d', '0', '/f'])
    if (backup?.ProxyServer) reg(['add', internetKey, '/v', 'ProxyServer', '/t', 'REG_SZ', '/d', backup.ProxyServer, '/f'])
    else { try { reg(['delete', internetKey, '/v', 'ProxyServer', '/f']) } catch {} }
    if (backup?.ProxyOverride) reg(['add', internetKey, '/v', 'ProxyOverride', '/t', 'REG_SZ', '/d', backup.ProxyOverride, '/f'])
    else { try { reg(['delete', internetKey, '/v', 'ProxyOverride', '/f']) } catch {} }
    settings.systemProxyEnabled = false
    delete settings.proxyBackup
  }
}

function setAutostart(enabled, settings) {
  const command = `"${path.join(root, 'MihomoLauncher.exe')}" --background`
  if (enabled) reg(['add', 'HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run', '/v', 'MihomoStandalone', '/t', 'REG_SZ', '/d', command, '/f'])
  else { try { reg(['delete', 'HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run', '/v', 'MihomoStandalone', '/f']) } catch {} }
  settings.autostart = enabled
}

async function startEngine() {
  if (!fs.existsSync(configFile)) throw new Error('请先导入订阅')
  if (await controllerAlive()) {
    const settings = loadSettings()
    setSystemProxy(true, settings); saveSettings(settings)
    if (settings.statsEnabled) startStats()
    return false
  }
  if (engine && !engine.killed) return true
  engine = spawn(mihomo, ['-d', root, '-f', configFile], { cwd: root, windowsHide: true, stdio: 'ignore' })
  engine.on('exit', () => {
    engine = null
    const settings = loadSettings()
    if (settings.systemProxyEnabled) { try { setSystemProxy(false, settings); saveSettings(settings) } catch {} }
  })
  // Geodata initialization can be slow on the first run. Keep the child alive while Mihomo finishes loading.
  for (let i = 0; i < 100; i++) {
    if (await controllerAlive()) {
      const settings = loadSettings()
      setSystemProxy(true, settings); saveSettings(settings)
      if (settings.statsEnabled) startStats()
      return true
    }
    await new Promise(resolve => setTimeout(resolve, 300))
  }
  throw new Error('代理服务启动失败，请检查配置文件')
}

async function stopEngine() {
  if (engine && !engine.killed) { engine.kill(); engine = null; return true }
  if (await controllerAlive()) throw new Error('当前代理由其他进程启动，请在原窗口停止')
  return false
}

function startStats() {
  if (stats && !stats.killed) return
  stats = spawn(node, [statsScript, '--duration', '0'], { cwd: root, windowsHide: true, stdio: 'ignore' })
  stats.on('exit', () => { stats = null })
}

function stopStats() { if (stats && !stats.killed) { stats.kill(); stats = null } }

async function state() {
  const settings = loadSettings()
  return {
    configured: fs.existsSync(configFile),
    engineRunning: Boolean(engine && !engine.killed) || await controllerAlive(),
    engineOwned: Boolean(engine && !engine.killed),
    statsRunning: Boolean(stats && !stats.killed),
    autostart: Boolean(settings.autostart),
    reportAvailable: fs.existsSync(reportFile),
    network: readNetwork(),
    saved: savedProfiles()
  }
}

async function handle(request, response) {
  if (request.method === 'OPTIONS') { response.writeHead(204, { 'Access-Control-Allow-Origin': 'http://127.0.0.1:19091', 'Access-Control-Allow-Headers': 'Content-Type, X-Mihomo-Control-Token' }); response.end(); return }
  if (request.headers['x-mihomo-control-token'] !== token()) { sendJson(response, 401, { error: '未授权' }); return }
  const url = new URL(request.url, 'http://127.0.0.1')
  try {
    if (request.method === 'GET' && url.pathname === '/api/state') { sendJson(response, 200, await state()); return }
    if (request.method === 'GET' && url.pathname === '/api/config') { sendJson(response, 200, { content: fs.existsSync(configFile) ? fs.readFileSync(configFile, 'utf8') : '' }); return }
    if (request.method === 'GET' && url.pathname === '/api/report') { sendJson(response, 200, fs.existsSync(reportFile) ? JSON.parse(fs.readFileSync(reportFile, 'utf8')) : null); return }
    if (request.method === 'GET' && url.pathname === '/api/network') { sendJson(response, 200, readNetwork()); return }
    if (request.method === 'GET' && url.pathname === '/api/rules/token') { sendJson(response, 200, { configured: Boolean(githubToken()) }); return }
    if (request.method === 'GET' && url.pathname === '/api/rules/check') { sendJson(response, 200, await checkRules()); return }
    const body = request.method === 'POST' ? JSON.parse(await readBody(request) || '{}') : null
    if (request.method === 'POST' && url.pathname === '/api/config') { await writeConfig(body.content); sendJson(response, 200, { ok: true }); return }
    if (request.method === 'POST' && url.pathname === '/api/import') { sendJson(response, 200, { ok: true, message: await runImport(body.mode, body.kind, body.data, body.allowHttp === true) }); return }
    if (request.method === 'POST' && url.pathname === '/api/egress/parse') { const { parseEgress } = require(importScript); sendJson(response, 200, { value: parseEgress(body) }); return }
    if (request.method === 'POST' && url.pathname === '/api/egress') { sendJson(response, 200, { ok: true, message: await saveEgress(body) }); return }
    if (request.method === 'POST' && url.pathname === '/api/network') { sendJson(response, 200, { ok: true, network: await saveNetwork(body), state: await state() }); return }
    if (request.method === 'POST' && url.pathname === '/api/rules/token') { sendJson(response, 200, { ok: true, configured: saveGithubToken(body.token) }); return }
    if (request.method === 'POST' && url.pathname === '/api/shortcut') { sendJson(response, 200, { ok: true, message: await createShortcut() }); return }
    if (request.method === 'POST' && url.pathname === '/api/rules/update') { sendJson(response, 200, { ok: true, result: await updateRules() }); return }
    if (request.method === 'POST' && url.pathname === '/api/engine') { const ok = body.enabled ? await startEngine() : await stopEngine(); sendJson(response, 200, { ok, state: await state() }); return }
    if (request.method === 'POST' && url.pathname === '/api/setting') {
      const settings = loadSettings()
      if (body.name === 'autostart') setAutostart(Boolean(body.value), settings)
      else if (body.name === 'stats') { if (body.value) { if (!(await controllerAlive())) throw new Error('请先启动代理服务'); startStats() } else stopStats(); settings.statsEnabled = Boolean(body.value) }
      else throw new Error('设置项无效')
      saveSettings(settings); sendJson(response, 200, { ok: true, state: await state() }); return
    }
    sendJson(response, 404, { error: '未找到接口' })
  } catch (error) { sendJson(response, 400, { error: error.message || '操作失败' }) }
}

ensurePrivate()
const server = http.createServer((request, response) => handle(request, response))
server.listen(port, '127.0.0.1', () => console.log(`Mihomo control bridge listening on 127.0.0.1:${port}`))
const saved = loadSettings()
if (saved.statsEnabled) controllerAlive().then(alive => { if (alive) startStats() }).catch(() => {})
let proxySyncBusy = false
async function syncSystemProxy() {
  if (proxySyncBusy) return
  proxySyncBusy = true
  try {
    const alive = await controllerAlive()
    const settings = loadSettings()
    if (alive && !settings.systemProxyEnabled) { setSystemProxy(true, settings); saveSettings(settings) }
    if (!alive && settings.systemProxyEnabled) { setSystemProxy(false, settings); saveSettings(settings) }
  } catch {} finally { proxySyncBusy = false }
}
const proxySyncTimer = setInterval(syncSystemProxy, 1200)
syncSystemProxy()
function cleanup() { clearInterval(proxySyncTimer); const settings = loadSettings(); if (settings.systemProxyEnabled) { try { setSystemProxy(false, settings); saveSettings(settings) } catch {} }; stopStats(); if (engine) engine.kill(); server.close() }
process.on('SIGINT', () => { cleanup(); process.exit(0) })
process.on('SIGTERM', () => { cleanup(); process.exit(0) })
process.on('exit', cleanup)

module.exports = { normalize: value => String(value || '').trim() }
