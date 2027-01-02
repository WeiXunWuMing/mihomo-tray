'use strict'

// Local control bridge for the optional Zashboard quick-settings panel.
// It only binds to loopback and never exposes these endpoints to the LAN.
const fs = require('node:fs')
const path = require('node:path')
const http = require('node:http')
const https = require('node:https')
const crypto = require('node:crypto')
const { spawn, spawnSync } = require('node:child_process')
const yaml = require('yaml')
const routes = require('./routes.cjs')
const { readSecret, panelReport } = require('./stats.cjs')

const updates = require('./updates.cjs')
// A manual overlay may replace versions.json while this process is still serving the old code.
const loadedAppSha = updates.status().local.app.sha
const root = path.dirname(__dirname)
const privateDir = path.join(root, 'private')
const configFile = path.join(privateDir, 'config.yaml')
const tokenFile = path.join(privateDir, 'control.token')
const settingsFile = path.join(privateDir, 'control-settings.json')
const reportFile = path.join(root, 'reports', 'traffic-stats.json')
const importScript = path.join(__dirname, 'import.cjs')
const statsScript = path.join(__dirname, 'stats.cjs')
const rulesDir = path.join(root, 'rules')
const bypassFile = path.join(rulesDir, routes.bypassFile)
const profileStateFile = path.join(privateDir, 'profile-state.json')
const mihomo = path.join(root, 'mihomo.exe')
const node = process.execPath
const system32 = path.join(process.env.SystemRoot,'System32')
const powershell = path.join(system32,'WindowsPowerShell/v1.0/powershell.exe')
const port = Number(process.env.MIHOMO_HELPER_PORT || 19092)
const maxBody = 4 * 1024 * 1024
const ruleBase = 'https://raw.githubusercontent.com/WeiXunWuMing/mihomo-tray/main/Windows/rules/'
let pendingRules = null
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

function saveProfileState(value) {
  const temp = `${profileStateFile}.${process.pid}.tmp`
  fs.writeFileSync(temp, `${JSON.stringify(value, null, 2)}\n`)
  fs.renameSync(temp, profileStateFile)
}

function readProfileState() {
  try { return JSON.parse(fs.readFileSync(profileStateFile, 'utf8')) } catch { return {} }
}

function loadSettings() {
  try { return JSON.parse(fs.readFileSync(settingsFile, 'utf8')) } catch { return {} }
}

function saveSettings(settings) {
  const temp = `${settingsFile}.${process.pid}.tmp`
  fs.writeFileSync(temp, `${JSON.stringify(settings, null, 2)}\n`)
  fs.renameSync(temp, settingsFile)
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
    let inputError
    const timer = setTimeout(() => { child.kill(); reject(new Error('操作超时')) }, timeout)
    child.stdout.on('data', value => out.push(value))
    child.stderr.on('data', value => err.push(value))
    child.on('error', error => { clearTimeout(timer); reject(error) })
    child.on('close', code => {
      clearTimeout(timer)
      if (inputError && (code===0 || !['EPIPE','EOF'].includes(inputError.code))) return reject(inputError)
      resolve({ code: code ?? 1, stdout: Buffer.concat(out).toString('utf8'), stderr: Buffer.concat(err).toString('utf8') })
    })
    child.stdin.on('error', error => { inputError = error })
    child.stdin.end(input)
  })
}

async function requireStopped() {
  if (engine || await controllerAlive()) throw new Error('请先关闭代理服务，再修改订阅或配置')
}

function replaceConfig(content) {
  const temp = path.join(privateDir, 'config-' + crypto.randomUUID() + '.tmp')
  try {
    fs.writeFileSync(temp, content, { flag: 'wx' })
    fs.renameSync(temp, configFile)
  } finally { if (fs.existsSync(temp)) fs.unlinkSync(temp) }
}

async function writeConfig(content, expected, ruleChange = false) {
  if (typeof content !== 'string' || Buffer.byteLength(content, 'utf8') > maxBody) throw new Error('配置内容超过 4 MiB')
  if (!ruleChange) await requireStopped()
  const doc = yaml.parseDocument(content,{logLevel:'silent'})
  if (doc.errors.length || !yaml.isMap(doc.contents)) throw new Error('无法读取配置文件，请检查 YAML 格式')
  checkPort(Number(doc.get('mixed-port')))
  const result = await run(mihomo, ['-t', '-d', root, '-f', '-'], content, 20000)
  if (result.code !== 0) throw new Error(ruleChange ? '分流规则校验失败，已保留原配置' : `内核校验失败：${(result.stderr || result.stdout).trim().slice(-500)}`)
  if (configText() !== expected) throw new Error('配置已被修改，请重新读取后再编辑')
  replaceConfig(content)
  return updates.hash(content)
}
function configText() { return fs.existsSync(configFile) ? fs.readFileSync(configFile,'utf8') : '' }

async function protectSource(value, decrypt=false) {
  const input = decrypt ? value : Buffer.from(JSON.stringify(value)).toString('base64')
  const operation = decrypt ? 'Unprotect' : 'Protect'
  const command = "$ErrorActionPreference='Stop'; Add-Type -AssemblyName System.Security; " +
    "$b=[Convert]::FromBase64String([Console]::In.ReadToEnd()); " +
    "[Console]::Write([Convert]::ToBase64String([Security.Cryptography.ProtectedData]::"+operation+"($b,$null,'CurrentUser')))"
  const result = await run(powershell,
    ['-NoProfile','-NonInteractive','-Command',command],input,12000)
  if (result.code || !result.stdout) throw new Error('本机凭据保护失败')
  return decrypt ? JSON.parse(Buffer.from(result.stdout,'base64').toString('utf8')) : result.stdout
}

function refreshStatus() {
  const r = readProfileState().refresh
  if (!r) return {enabled:false}
  const {hours, last, next, note, failed, allowHttp, renew} = r
  return {enabled:true, hours, last, next, note, failed, allowHttp, renew}
}

function checkRefresh(ok,message) {
  if (!ok) throw Object.assign(new Error(message),{safe:true})
}

async function coreRequest(resource,options={}) {
  const res = await fetch('http://127.0.0.1:19091/'+resource,{
    ...options, headers:{Authorization:'Bearer '+readSecret(),'Content-Type':'application/json'},
    signal:AbortSignal.timeout(12000),redirect:'error'
  })
  if (!res.ok) throw new Error('内核拒绝更新')
  return res
}
const reload = payload => coreRequest('configs?force=false',{method:'PUT',body:JSON.stringify({payload})})

async function applyNodes(current,plan,next,original) {
  const owned = engine
  const live = await controllerAlive()
  checkRefresh(!live || owned,'当前内核由外部启动，请先关闭后再更新')
  checkRefresh(!owned || live,'内核尚未就绪')
  const {content,config} = plan
  if (content) {
    checkRefresh(Buffer.byteLength(content)<=maxBody,'配置超过大小限制')
    const result = await run(mihomo,['-t','-d',root,'-f','-'],content,20000)
    checkRefresh(result.code===0,'新节点未通过内核校验')
    if (live) {
      const {proxies} = await (await coreRequest('proxies')).json()
      for (const group of config['proxy-groups']) {
        const selected = proxies[group.name]?.now
        if (group.name==='🔒 WMSXWD 客户端' && proxies[group.name]?.hidden && selected==='🚀 节点选择') continue
        if (selected && selected!=='DIRECT' && group.type==='select' && !group.proxies.includes(selected))
          checkRefresh(false,'当前选择的节点已移除，请切换节点后再更新')
      }
    }
  }
  checkRefresh(owned===engine && current===fs.readFileSync(configFile,'utf8') &&
    JSON.stringify(original)===JSON.stringify(readProfileState()),'配置已更改，请重新更新')
  if (content) replaceConfig(content)
  try {
    if (content && live) await reload(content)
    saveProfileState(next)
  } catch (e) {
    if (content && fs.readFileSync(configFile,'utf8')===content) {
      replaceConfig(current)
      if (live && owned===engine) {
        try { await reload(current) }
        catch { checkRefresh(false,'已恢复原文件，内核状态待确认，请检查代理服务') }
      }
    }
    throw e
  }
}

async function refreshSubscription(body) {
  const original = readProfileState()
  const saved = original.refresh
  const setup = body.action==='enable'
  if (body.action==='disable') {
    delete original.refresh
    saveProfileState(original)
    return '已关闭自动更新并清除保存的订阅凭据'
  }
  checkRefresh(setup || (body.action==='refresh' && saved),'请先设置自动更新')
  const {fetchSubscription,loadWmsMap,refreshPlan,nodeId} = require(importScript)
  const hours = setup ? body.hours : saved.hours
  checkRefresh(Number.isInteger(hours) && hours>=1 && hours<=168,'更新间隔为 1 至 168 小时')
  let source
  if (setup) {
    if (body.kind==='wms') {
      checkRefresh(typeof body.email==='string' && /^\S+@\S+\.\S+$/.test(body.email) && typeof body.password==='string' && body.password.length>0,'请填写服务商邮箱和密码')
      source={kind:'wms',email:body.email,password:body.password,allowHttp:body.allowHttp===true,renew:body.renew===true}
    } else {
      checkRefresh(body.kind==='normal' && typeof body.url==='string' && /^https:\/\//i.test(body.url),'请填写可重复使用的 HTTPS 订阅地址')
      source={kind:'normal',url:body.url}
    }
  }
  try {
    const current = fs.readFileSync(configFile,'utf8')
    if (!setup) {
      checkRefresh(saved.id===nodeId(yaml.parse(current)),'本机节点已被手动替换，请重新设置自动更新')
      source=await protectSource(saved.sealed,true)
    }
    const wms=source.kind==='wms'
    const {text,hours:hint}=await fetchSubscription(source)
    const mapping=wms ? (await loadWmsMap()).hosts : {}
    const plan=refreshPlan(current,text,wms,mapping)
    if (!source.renew) {delete source.email; delete source.password}
    const sealed = !setup && !wms ? saved.sealed : await protectSource(source)
    const last=Date.now()
    const next=last+Math.min(hours,Number.isInteger(hint) && hint>0 ? hint : hours)*3600000
    const note=plan.info.nodes+' 个节点 · '+plan.note+(wms?' · 客户端 '+plan.info.client+' · 映射 '+plan.info.mapped:'')
    await applyNodes(current,plan,{...original,
      subscription:{kind:source.kind,mode:'auto',savedAt:new Date(last).toISOString()},
      refresh:{hours,last,next,note,id:plan.id,sealed,allowHttp:source.allowHttp,renew:source.renew}
    },original)
    return note
  } catch (e) {
    const note = e.safe===true ? e.message : '更新失败，请检查网络、凭据和订阅内容'
    if (!setup && JSON.stringify(original)===JSON.stringify(readProfileState())) {
      const pause = [401,403,404,410].includes(e.status) || /重新设置|登录失败/.test(note)
      saved.next = pause ? null : Date.now()+3600000
      saved.failed = true
      saved.note = note
      saveProfileState(original)
    }
    throw new Error(note)
  }
}

async function runImport(mode, kind, data, allowHttp = false) {
  await requireStopped()
  if (!['file', 'https', 'http'].includes(mode) || !['normal', 'wms'].includes(kind)) throw new Error('导入参数无效')
  if (mode === 'http' && !allowHttp) throw new Error('HTTP 订阅需要明确确认风险')
  const args = [importScript, mode, kind]
  if (allowHttp) args.push('--allow-http')
  const result = await run(node, args, data, 30000)
  if (result.code !== 0) throw new Error((result.stderr || result.stdout || '导入失败').trim().slice(-800))
  saveProfileState({ subscription: { kind, mode, savedAt: new Date().toISOString() } })
  return result.stdout.trim()
}
async function saveEgress(value) {
  await requireStopped()
  if (!value || !['ISP', '住宅'].includes(value.name)) throw new Error('代理服务商名称无效')
  const result = await run(node, [importScript, 'exit'], JSON.stringify(value), 20000)
  if (result.code !== 0) throw new Error((result.stderr || result.stdout || '代理保存失败').trim().slice(-800))
  return result.stdout.trim()
}

function readNetwork() {
  if (!fs.existsSync(configFile)) return { port: 17901, allowLan: false, bindAddress: '127.0.0.1', tun: false, autoRoute: false, autoDetectInterface: false }
  const c = yaml.parse(fs.readFileSync(configFile, 'utf8')) || {}
  const port = Number(c['mixed-port'])
  return {
    port: Number.isInteger(port) && port >= 1 && port <= 65535 ? port : null,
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
    if (item?.server && Number(item.port) > 0 && Number(item.port) <= 65535) {
      egress[name] = { configured: true, type: item.type, server: item.server, port: Number(item.port),
        hasUsername: Boolean(item.username), hasPassword: Boolean(item.password) }
    }
  }
  const nodes = (c.proxies || []).filter(item => item && item.name && !['ISP', '\u4f4f\u5b85'].includes(item.name)).length
  const aiGroup = (c['proxy-groups'] || []).find(group => typeof group?.name === 'string' && /AI/.test(group.name) && Array.isArray(group.proxies) && group.proxies.some(value => ['ISP', '\u4f4f\u5b85'].includes(value)))
  const aiDefault = Array.isArray(aiGroup?.proxies) ? aiGroup.proxies.filter(value => ['ISP', '\u4f4f\u5b85'].includes(value)) : []
  const { kind = 'saved-config', savedAt = null } = profile.subscription || {}
  return { subscription: { kind, savedAt, nodes }, egress, aiDefault }
}

function checkPort(number) {
  if (!Number.isInteger(number) || number < 1 || number > 65535) throw new Error('代理端口必须是 1 到 65535 之间的整数')
  if ([19091,19092,port].includes(number)) throw new Error('该端口由控制器或控制中心保留，请换一个端口')
}

async function saveNetwork(value) {
  const original = fs.readFileSync(configFile, 'utf8')
  const doc = yaml.parseDocument(original,{logLevel:'silent'})
  if (doc.errors.length || !yaml.isMap(doc.contents)) throw new Error('无法读取配置文件，请检查 YAML 格式')
  if (value.port !== undefined) doc.set('mixed-port',Number(value.port))
  if (typeof value.allowLan==='boolean' && value.allowLan !== (doc.get('allow-lan')===true)) {
    doc.set('allow-lan',value.allowLan)
    doc.set('bind-address',value.allowLan ? '0.0.0.0' : '127.0.0.1')
  }
  if (typeof value.tun==='boolean' && value.tun !== (doc.getIn(['tun','enable'])===true)) {
    if (doc.get('tun') == null) doc.set('tun',doc.createNode({}))
    for (const key of ['enable','auto-route','auto-detect-interface']) doc.setIn(['tun',key],value.tun)
    if (value.tun && !doc.getIn(['tun','stack'])) doc.setIn(['tun','stack'],'mixed')
  }
  await writeConfig(doc.toString({lineWidth:0}),original)
  return readNetwork()
}

function fetchRule(name, agent) {
  return new Promise((resolve, reject) => {
    const u = new URL(ruleBase + name)
    if (u.protocol !== 'https:' || u.hostname !== 'raw.githubusercontent.com') return reject(new Error('规则地址不受信任'))
    const headers = { Accept: 'text/plain', 'User-Agent': 'mihomo-tray-rules', 'Cache-Control':'no-cache' }
    const req = https.get(u, { agent, rejectUnauthorized: true, headers, signal: AbortSignal.timeout(15000) }, response => {
      if (response.statusCode === 404 && ['residential.yaml', 'ai.yaml'].includes(name)) { response.resume(); resolve(null); return }
      if (response.statusCode !== 200) { response.resume(); reject(new Error(`GitHub ${name} 返回 HTTP ${response.statusCode}`)); return }
      const chunks = []; let size = 0
      response.on('data', chunk => { size += chunk.length; if (size > 4 * 1024 * 1024) response.destroy(new Error('规则文件超过 4 MiB')); else chunks.push(chunk) })
      response.on('error', reject)
      response.on('end', () => resolve(Buffer.concat(chunks)))
    })
    req.on('error', error => reject(error.code === 'ABORT_ERR' ? new Error('下载 ' + name + ' 超时') : error))
  })
}

async function checkRules() {
  pendingRules = null
  if (!fs.existsSync(configFile)) throw new Error('请先导入订阅')
  const current = fs.readFileSync(configFile, 'utf8')
  const proxyEnv = await controllerAlive() ? { HTTPS_PROXY: 'http://127.0.0.1:' + readNetwork().port } : undefined
  const agent = new https.Agent({ proxyEnv, keepAlive: true, maxSockets: 3 })
  const remote = {}
  try {
    await Promise.all(['manifest.json', ...routes.ruleFiles].map(async name => { remote[name] = await fetchRule(name, agent) }))
  } finally { agent.destroy() }
  const {proxyBypass,...version}=updates.verifyRules(remote['manifest.json'],remote)
  const settings=loadSettings(), known=settings.ruleVersion
  // Old helpers may have checked this same revision before they understood the bypass list.
  const conflict = known?.rev === version.rev && (known.digest !== version.digest ||
    (known.bypassDigest && known.bypassDigest !== version.bypassDigest))
  if (version.rev < known?.rev || conflict)
    throw new Error('规则清单版本过旧或同一版本内容冲突，已保留当前规则')
  const changes = []
  for (const name of routes.downloads) {
    const bytes = remote[name]
    if (!bytes.length) throw new Error('下载的规则文件为空，请稍后重试')
    const target = path.join(rulesDir, name)
    const old = fs.existsSync(target) ? fs.readFileSync(target) : null
    if (!old || old.toString().replaceAll('\r\n', '\n') !== bytes.toString().replaceAll('\r\n', '\n')) {
      changes.push({ name, target, old, bytes })
    }
  }
  const plan = routes.mergeRoutes(current, remote)
  const old = fs.existsSync(bypassFile) ? fs.readFileSync(bypassFile) : null
  if (proxyOverride(proxyBypass) !== proxyOverride(localBypass(old))) {
    changes.push({ name:'系统代理绕过列表（' + proxyBypass.length + ' 项）', target:bypassFile,
      old, bytes:Buffer.from(JSON.stringify({proxyBypass})) })
  }
  if(!known || version.rev>known.rev || version.bypassDigest!==known.bypassDigest) saveSettings({...settings,ruleVersion:version})
  const changed = [...changes.map(item => item.name), ...plan.changed]
  // Bind the update to this config without caching its credentials.
  const hash = crypto.createHash('sha256').update(current).digest('hex')
  pendingRules = changed.length ? { id: crypto.randomUUID(), changes, remote, hash } : null
  return { changed, skipped: plan.skipped, updateAvailable: changed.length > 0, checkId: pendingRules?.id }
}

function writeRule(target, bytes) {
  const temp = `${target}.${process.pid}.tmp`
  fs.writeFileSync(temp, bytes)
  fs.renameSync(temp, target)
}

async function updateRules(checkId) {
  if (!pendingRules || pendingRules.id !== checkId) throw new Error('请重新检查规则更新')
  const { changes, remote, hash } = pendingRules
  pendingRules = null
  const owner = engine
  const live = await controllerAlive()
  if (owner && !live) throw new Error('内核尚未就绪，请稍后重试')
  const current = fs.readFileSync(configFile, 'utf8')
  if (crypto.createHash('sha256').update(current).digest('hex') !== hash) throw new Error('本地配置已更改，请重新检查')
  const plan = routes.mergeRoutes(current, remote)
  const bypass = changes.find(item => item.target === bypassFile)
  const coreChanged = plan.changed.length || changes.some(item => item !== bypass)
  if (live && coreChanged) await verifyListener(readNetwork().port,owner)
  for (const { target, old } of changes) {
    if (old ? !fs.existsSync(target) || !fs.readFileSync(target).equals(old) : fs.existsSync(target)) {
      throw new Error('本地规则已更改，请重新检查')
    }
  }
  fs.mkdirSync(rulesDir, { recursive: true })
  let replaced = false, reloading = false
  const written = []
  try {
    for (const item of changes) {
      if (item === bypass) continue
      writeRule(item.target, item.bytes)
      written.push(item)
    }
    if (plan.changed.length) {
      await writeConfig(plan.content, current, true)
      replaced = true
    } else if (coreChanged) {
      const result = await run(mihomo, ['-t', '-d', root, '-f', configFile], '', 20000)
      if (result.code !== 0) throw new Error('下载规则校验失败，已恢复原文件')
    }
    if (owner !== engine || configText() !== plan.content) throw new Error('代理或配置已更改，请重新检查')
    if (live && coreChanged) {
      reloading = true
      await reload(plan.content)
    }
    if (bypass) {
      writeRule(bypassFile, bypass.bytes)
      written.push(bypass)
      if (live) refreshBypass(localBypass(bypass.bytes))
    }
  } catch (error) {
    for (const { target, old } of written.reverse()) {
      if (old) writeRule(target, old)
      else fs.unlinkSync(target)
    }
    if (replaced && configText() === plan.content) replaceConfig(current)
    if (reloading && owner === engine) {
      try { await reload(current) }
      catch { throw new Error('已恢复原文件，内核状态待确认，请检查代理服务') }
    }
    throw error
  }
  return { files: changes.length + plan.changed.length }
}

async function createShortcut() {
  const result = await run(powershell, ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', path.join(__dirname, 'manage.ps1'), 'CreateShortcut'], '', 15000)
  if (result.code !== 0) throw new Error((result.stderr || result.stdout || '快捷方式创建失败').trim().slice(-500))
  return result.stdout.trim() || '已创建桌面快捷方式'
}

function reg(args) {
  const result = spawnSync(path.join(system32,'reg.exe'), args, { windowsHide: true, encoding: 'utf8', timeout:5000 })
  if (result.status !== 0) throw new Error((result.stderr || '注册表操作失败').trim())
  return result.stdout || ''
}

const internetKey = 'HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings'
function readProxy() {
  // A successful key query distinguishes absent values from failed /v queries.
  const rows = reg(['query',internetKey]).trim().split(/\r?\n/)
  if (rows.shift().toLowerCase() !== internetKey.replace('HKCU','HKEY_CURRENT_USER').toLowerCase())
    throw new Error('无法确认 Windows 代理设置')
  const current = {ProxyEnable:null,ProxyServer:null,ProxyOverride:null}
  for (const name of Object.keys(current)) {
    const line = rows.find(row=>row.trimStart().split(/\s+/,1)[0].toLowerCase()===name.toLowerCase())
    if (!line) continue
    const match = line.trim().match(/^\S+\s+(REG_DWORD|REG_SZ)(?:\s+(.*))?$/i)
    const value = match?.[2] ?? ''
    if (!match || value.includes('\uFFFD') || (name==='ProxyEnable'
      ? match[1]!=='REG_DWORD' || !/^(?:0x0*)?[01]$/i.test(value)
      : match[1]!=='REG_SZ')) throw new Error('无法读取 Windows 代理设置，请检查后重试')
    current[name] = name==='ProxyEnable' ? Number(value) : value
  }
  return current
}

function writeProxy(current, target) {
  // During restore keep our address until the flag and exceptions have been verified.
  let changed = false
  for (const [name,value] of Object.entries(target)) {
    if (current[name]===value) continue
    if (value==null) reg(['delete',internetKey,'/v',name,'/f'])
    else reg(['add',internetKey,'/v',name,'/t',name==='ProxyEnable'?'REG_DWORD':'REG_SZ','/d',String(value),'/f'])
    const after=readProxy()
    if (after[name]!==value) throw new Error('Windows 未保存代理设置，请检查后重试')
    if (Object.keys(current).some(key=>key!==name && after[key]!==current[key]))
      throw new Error('Windows 代理设置已发生变化，请检查后重试')
    current=after
    changed = true
  }
  return changed
}

// A previous crash or an old tray may have left this same listener enabled.
function sameListener(server, own) {
  const localPort = value => /^(?:http:\/\/)?(?:127\.0\.0\.1|localhost|\[::1\]):(\d+)\/?$/i.exec(value)?.[1]
  const port = localPort(own)
  return !!port && localPort(server) === port
}

function notifyProxyChange() {
  const command = `$ErrorActionPreference='Stop'
    Add-Type -Name Options -Namespace WinInet -MemberDefinition '[DllImport("wininet.dll")] public static extern bool InternetSetOption(IntPtr h, int option, IntPtr buffer, int size);'
    foreach ($option in 39,37) {
      if (![WinInet.Options]::InternetSetOption([IntPtr]::Zero,$option,[IntPtr]::Zero,0)) { exit 1 }
    }`
  const result = spawnSync(powershell, ['-NoProfile','-NonInteractive','-Command',command],
    { windowsHide:true, timeout:5000 })
  return result.status === 0
}

let nextProxyNotification = 0
function refreshProxy(settings) {
  nextProxyNotification = Date.now()+30000
  if (!notifyProxyChange()) return
  delete settings.proxyNotifyPending
  // The pending flag is already on disk. A failed cleanup just retries the notification.
  try { saveSettings(settings) } catch { settings.proxyNotifyPending = true }
}

function localBypass(bytes = fs.existsSync(bypassFile) ? fs.readFileSync(bypassFile) : null) {
  return bytes ? routes.proxyBypass(JSON.parse(bytes)) : []
}

function proxyOverride(list) {
  return ['<local>', ...list].join(';')
}

function ownsProxy(settings, proxy) {
  return Boolean(settings.systemProxyEnabled && proxy?.ProxyEnable===1 && proxy.ProxyServer===settings.appliedProxy)
}

function refreshBypass(list) {
  const settings = loadSettings()
  if (!settings.systemProxyEnabled) return
  const current = readProxy()
  if (!ownsProxy(settings,current) || current.ProxyOverride !== (settings.appliedProxyOverride ?? '<local>')) return
  const next = proxyOverride(list)
  if (next === current.ProxyOverride) return
  try {
    writeProxy(current, {ProxyOverride:next})
    settings.appliedProxyOverride = next
    settings.proxyNotifyPending = true
    saveSettings(settings)
  } catch (error) {
    const after = readProxy()
    if (ownsProxy(settings,after) && after.ProxyOverride === next) {
      writeProxy(after, {ProxyOverride:current.ProxyOverride})
      notifyProxyChange()
    }
    throw error
  }
  refreshProxy(settings)
}

function setSystemProxy(enabled, settings = loadSettings(), verifiedPort) {
  if (!enabled && !settings.proxyBackup && !settings.systemProxyEnabled) return
  if (enabled && settings.proxyBackup && !settings.systemProxyEnabled) setSystemProxy(false,settings)
  if (enabled) checkPort(verifiedPort)
  const own = settings.appliedProxy && !enabled ? settings.appliedProxy : '127.0.0.1:'+(verifiedPort ?? readNetwork().port)
  const current = readProxy()
  if (enabled) {
    // Persist the original settings before writing, but only claim a verified takeover.
    settings.proxyBackup ||= current
    settings.appliedProxy = own
    settings.appliedProxyOverride = proxyOverride(localBypass())
    settings.systemProxyEnabled = false
    saveSettings(settings)
    try {
      if (writeProxy(current, {ProxyServer:own,ProxyOverride:settings.appliedProxyOverride,ProxyEnable:1})) settings.proxyNotifyPending = true
    }
    catch (error) {
      setSystemProxy(false,settings)
      throw error
    }
    settings.systemProxyEnabled = true
  } else {
    // Do not touch a replacement proxy. A manual switch-off still leaves our address behind.
    settings.systemProxyEnabled = false
    if (current.ProxyServer===own) {
      const backup = settings.proxyBackup || {}
      const restore = current.ProxyEnable===1 && Number(backup.ProxyEnable)===1 &&
        backup.ProxyServer && !sameListener(backup.ProxyServer,own)
      const target = {
        ProxyEnable: restore ? 1 : 0,
        ProxyOverride: current.ProxyOverride===(settings.appliedProxyOverride ?? '<local>') ? backup.ProxyOverride ?? null : current.ProxyOverride,
        ProxyServer: backup.ProxyServer ?? null
      }
      if (Object.keys(target).some(name=>current[name]!==target[name])) {
        settings.proxyNotifyPending = true
        saveSettings(settings)
        writeProxy(current, target)
      }
    }
    delete settings.proxyBackup
    delete settings.appliedProxy
    delete settings.appliedProxyOverride
  }
  saveSettings(settings)
  if (settings.proxyNotifyPending) refreshProxy(settings)
}

function setAutostart(enabled, settings) {
  const command = `"${path.join(root, 'MihomoLauncher.exe')}" --background`
  if (enabled) reg(['add', 'HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run', '/v', 'MihomoStandalone', '/t', 'REG_SZ', '/d', command, '/f'])
  else { try { reg(['delete', 'HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run', '/v', 'MihomoStandalone', '/f']) } catch {} }
  settings.autostart = enabled
}

function tcpListeners() {
  const result=spawnSync(path.join(system32,'netstat.exe'),['-ano'],{windowsHide:true,encoding:'utf8',timeout:5000,maxBuffer:8*1024*1024})
  if(result.status!==0) throw new Error('无法核实本机监听端口，未接管系统代理')
  const rows=[]
  for(const line of result.stdout.split('\n')) {
    const m=line.match(/^\s*TCP\s+(\S+):(\d+)\s+\S+:0\s+\S+\s+(\d+)\s*$/)
    if(m) rows.push({host:m[1],port:Number(m[2]),pid:Number(m[3])})
  }
  return rows
}

// Mihomo may answer /version even when the mixed listener failed to bind.
async function verifyListener(mixed,child) {
  checkPort(mixed)
  const res=await fetch('http://127.0.0.1:19091/configs',{
    headers:{Authorization:'Bearer '+readSecret()},signal:AbortSignal.timeout(2500),redirect:'error'
  })
  if(!res.ok || (await res.json())['mixed-port']!==mixed)
    throw new Error('内核未启用配置的代理端口 '+mixed+'，请检查端口占用')
  const rows=tcpListeners()
  const owners=n=>rows.filter(r=>r.port===n && ['0.0.0.0','127.0.0.1','[::]'].includes(r.host)).map(r=>r.pid)
  const pid=child?.pid ?? owners(19091)[0]
  if(!pid || ![19091,mixed].every(n=>owners(n).includes(pid) && owners(n).every(p=>p===pid)))
    throw new Error('本机代理端口与控制器未由同一内核监听，请检查端口和监听地址')
  if(!child) {
    const result=spawnSync(powershell,['-NoProfile','-NonInteractive','-Command',
      'if ((Get-Process -Id '+pid+').Path -ne $env:EXPECTED_CORE) {exit 1}'],
      {env:{...process.env,EXPECTED_CORE:mihomo},windowsHide:true,timeout:5000})
    if(result.status!==0) throw new Error('无法确认外部内核来自本目录，未接管系统代理')
  }
  if(child!==engine || child?.killed || mixed!==readNetwork().port) throw new Error('代理状态已变化，请重新启动')
}

async function startEngine(takeProxy=true) {
  if (!fs.existsSync(configFile)) throw new Error('请先导入订阅')
  const mixed=readNetwork().port
  checkPort(mixed)
  if (!readSecret()) throw new Error('未找到有效的控制器密钥，请检查配置文件')
  if (await controllerAlive()) {
    const settings = loadSettings()
    // Reopening the dashboard must respect a manual switch-off or another proxy taking over.
    await verifyListener(mixed,engine)
    if (!engine && takeProxy && !settings.systemProxyEnabled) setSystemProxy(true, settings,mixed)
    if (settings.statsEnabled) startStats()
    return false
  }
  if (engine) throw new Error('内核进程仍在运行，控制器未响应，请先停止代理服务再重试')
  const occupied=tcpListeners().find(r=>r.port===mixed || r.port===19091)
  if(occupied) throw new Error('端口 '+occupied.port+' 已被占用，未启动代理')
  engine = spawn(mihomo, ['-d', root, '-f', configFile], { cwd: root, windowsHide: true, stdio: 'ignore' })
  const child = engine
  child.once('error', () => { if (!child.pid && engine===child) engine = null })
  child.once('exit', () => {
    if (engine !== child) return
    engine = null
    stopStats()
    // Planned stops await exit and report restore errors to the caller.
    if (!child.killed) { try { setSystemProxy(false) } catch {} }
  })
  const deadline = Date.now()+30000
  for (let i = 0; i < 100 && engine === child && Date.now()<deadline; i++) {
    if (await controllerAlive() && engine === child) {
      const settings = loadSettings()
      try {
        await verifyListener(mixed,child)
        if (takeProxy) setSystemProxy(true, settings,mixed)
      }
      catch (error) {
        // Stop only the child started here. Keep the journal if rollback also fails.
        await stopEngine()
        throw error
      }
      if (settings.statsEnabled) startStats()
      return true
    }
    await new Promise(resolve => setTimeout(resolve, 300))
  }
  if (engine === child) {
    await stopChild(child)
    throw new Error('启动超时，已停止本次启动的内核。请检查控制器端口 19091 和密钥')
  }
  throw new Error('代理服务启动失败，请检查配置文件和端口占用')
}

function stopChild(child) {
  return new Promise((resolve, reject) => {
    if (child.exitCode !== null || child.signalCode) return resolve()
    child.once('exit', resolve)
    if (!child.killed && !child.kill()) reject(new Error('无法停止服务'))
  })
}

async function stopEngine() {
  const child = engine
  if (child) await stopChild(child)
  else if (await controllerAlive()) throw new Error('当前代理由其他进程启动，请在原窗口停止')
  stopStats()
  setSystemProxy(false)
  return Boolean(child)
}

function startStats() {
  if (stats && !stats.killed) return
  const child = spawn(node, [statsScript, '--duration', '0'], { cwd: root, windowsHide: true, stdio: 'ignore' })
  stats = child
  const clear = () => { if (stats===child) stats = null }
  child.once('exit', clear)
  child.once('error', clear)
}

function stopStats() { if (stats && !stats.killed) { stats.kill(); stats = null } }


let updating = false, editing = 0, retired = false, checkInFlight
let updateNote = '', updateFailed = false
function checkUpdates() {
  if (!checkInFlight) checkInFlight = (async () => {
    updateNote = ''
    updateFailed = false
    try { await updates.inspect(await controllerAlive() ? readNetwork().port : null) }
    catch (e) { updateFailed = true; updateNote = '检查失败，请稍后重试'; throw new Error(updateNote) }
    finally { checkInFlight = null }
  })()
  return checkInFlight
}

async function pauseOwned() {
  await Promise.all([stats, engine].filter(Boolean).map(stopChild))
  setSystemProxy(false)
}
function replaceHelper(wasRunning,takeProxy) {
  return new Promise((resolve, reject) => {
    const next = spawn(node, [__filename, wasRunning ? '--resume' : '--idle'], {
      cwd:root, detached:true, windowsHide:true, stdio:['ignore','ignore','ignore','ipc'],
      env:{...process.env,MIHOMO_RESUME_PROXY:takeProxy?'1':'0'}
    })
    let cancelling = false
    let timer = setTimeout(() => {
      cancelling = true
      if (next.connected) next.send('abort', () => {})
      // Windows kill() would orphan the child core. Give it time to restore first.
      timer = setTimeout(() => {
        if (next.pid && next.exitCode===null && !next.signalCode)
          spawnSync(path.join(system32,'taskkill.exe'),['/PID',String(next.pid),'/T','/F'],{windowsHide:true,timeout:10000})
      }, 30000)
    }, 45000)
    const fail = () => { clearTimeout(timer); reject(new Error('新版控制中心启动失败')) }
    next.once('error', () => { if (!next.pid) fail() })
    next.once('exit', fail)
    next.once('message', value => {
      if (value !== 'ready' || cancelling) return
      clearTimeout(timer)
      next.removeListener('exit', fail)
      next.disconnect()
      next.unref()
      retired = true
      resolve()
    })
  })
}

async function applyUpdate(files, wasRunning) {
  clearInterval(proxySyncTimer)
  let takeProxy=false
  try {
    if (wasRunning) takeProxy=(await state(true)).windowsProxyOwned
    await pauseOwned()
    await new Promise(done => server.close(done))
    await updates.install(files, () => replaceHelper(wasRunning,takeProxy))
    process.exit(0)
  } catch (e) {
    updateFailed = true
    updateNote = e.message.includes('回滚') ? e.message : '更新未完成，已取消'
    if (!server.listening) server.listen(port, '127.0.0.1')
    try { if (wasRunning && !engine) await startEngine(takeProxy) } catch { updateNote += '，请重新启动代理' }
    proxySyncTimer = setInterval(syncSystemProxy, 1200)
    updating = false
  }
}

async function state(checkProxy = false) {
  const engineRunning = Boolean(engine && !engine.killed) || await controllerAlive()
  const settings = loadSettings()
  let proxy
  if (engineRunning || checkProxy || settings.proxyBackup || settings.proxyNotifyPending) {
    try { proxy = readProxy() } catch {}
  }
  return {
    configured: fs.existsSync(configFile),
    routeUpdates: true,
    subscriptionUpdate: refreshStatus(),
    updates: { ...updates.status(), auto:!!settings.checkUpdates, note:updateNote, failed:updateFailed, busy:updating },
    helperPort: port,
    loadedAppSha,
    engineRunning,
    windowsProxyEnabled: proxy ? proxy.ProxyEnable===1 : null,
    windowsProxyOwned: ownsProxy(settings,proxy),
    proxyRestorePending: !engineRunning && Boolean(settings.proxyBackup),
    proxyNotifyPending: Boolean(settings.proxyNotifyPending),
    engineOwned: Boolean(engine && !engine.killed),
    statsRunning: Boolean(stats && !stats.killed),
    statsEnabled: Boolean(settings.statsEnabled),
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
  const editingRequest = (request.method === 'POST' && url.pathname !== '/api/update/install') || url.pathname==='/api/rules/check'
  if (updating && url.pathname !== '/api/state') return sendJson(response, 409, {error:'更新中，请稍候'})
  if (editingRequest && editing) return sendJson(response, 409, {error:'已有操作进行中，请稍候'})
  if (editingRequest) editing++
  try {
    if (request.method === 'GET' && url.pathname === '/api/update/check') {
      await checkUpdates()
      return sendJson(response, 200, await state())
    }
    if (request.method === 'GET' && url.pathname === '/api/state') { sendJson(response, 200, await state()); return }
    if (request.method === 'GET' && url.pathname === '/api/config') {
      const content=configText()
      return sendJson(response,200,{content,revision:updates.hash(content)})
    }
    if (request.method === 'GET' && url.pathname === '/api/report') {
      return sendJson(response,200,fs.existsSync(reportFile) ? panelReport(JSON.parse(fs.readFileSync(reportFile,'utf8'))) : null)
    }
    if (request.method === 'GET' && url.pathname === '/api/network') { sendJson(response, 200, readNetwork()); return }
    if (request.method === 'GET' && url.pathname === '/api/rules/check') { sendJson(response, 200, await checkRules()); return }
    const body = request.method === 'POST' ? JSON.parse(await readBody(request) || '{}') : null
    if (request.method === 'POST' && url.pathname === '/api/update/install') {
      if (editing || updating || body.confirm !== true) throw new Error('请完成当前操作后确认更新')
      updating = true
      try {
        const current = await state()
        if (current.engineRunning && !current.engineOwned) throw new Error('请先关闭外部启动的内核')
        const files = await updates.prepare(body.channel, body.id, current.engineRunning ? current.network.port : null)
        if (response.destroyed || current.engineOwned !== Boolean(engine) || (!engine && await controllerAlive())) throw new Error('代理状态已变化，请重新检查')
        response.once('finish', () => applyUpdate(files, current.engineOwned))
        response.once('close', () => { if (!response.writableFinished) updating = false })
        return sendJson(response, 202, {ok:true})
      } catch (e) { updating = false; throw e }
    }
    if (request.method === 'POST' && url.pathname === '/api/config') {
      const original=configText()
      if (body.revision!==updates.hash(original)) throw new Error('配置已变更，请重新读取配置再保存')
      const revision=await writeConfig(body.content,original)
      const profile = readProfileState()
      if (profile.refresh && profile.refresh.id!==require(importScript).nodeId(yaml.parse(body.content))) {
        delete profile.refresh
        saveProfileState(profile)
      }
      return sendJson(response, 200, { ok: true, revision })
    }
    if (request.method === 'POST' && url.pathname === '/api/subscription') {
      return sendJson(response, 200, {message:await refreshSubscription(body)})
    }
    if (request.method === 'POST' && url.pathname === '/api/import') { sendJson(response, 200, { ok: true, message: await runImport(body.mode, body.kind, body.data, body.allowHttp === true) }); return }
    if (request.method === 'POST' && url.pathname === '/api/egress/parse') { const { parseEgress } = require(importScript); sendJson(response, 200, { value: parseEgress(body) }); return }
    if (request.method === 'POST' && url.pathname === '/api/egress') { sendJson(response, 200, { ok: true, message: await saveEgress(body) }); return }
    if (request.method === 'POST' && url.pathname === '/api/network') { sendJson(response, 200, { ok: true, network: await saveNetwork(body), state: await state() }); return }
    if (request.method === 'POST' && url.pathname === '/api/shortcut') { sendJson(response, 200, { ok: true, message: await createShortcut() }); return }
    if (request.method === 'POST' && url.pathname === '/api/rules/update') { sendJson(response, 200, { ok: true, result: await updateRules(body.checkId) }); return }
    if (request.method === 'POST' && url.pathname === '/api/engine') {
      const ok = body.enabled ? await startEngine() : await stopEngine()
      const current = await state(true)
      if (!body.enabled && current.engineRunning) throw new Error('代理服务仍在运行，请检查内核状态')
      return sendJson(response, 200, { ok, state: current })
    }
    if (request.method === 'POST' && url.pathname === '/api/proxy/retry') {
      const settings = loadSettings()
      if (!engine && settings.proxyBackup && !(await controllerAlive())) setSystemProxy(false)
      else if (settings.proxyNotifyPending) refreshProxy(settings)
      return sendJson(response, 200, { state: await state(true) })
    }
    if (request.method === 'POST' && url.pathname === '/api/setting') {
      if (body.name === 'stats' && body.value && !(await controllerAlive())) throw new Error('请先启动代理服务')
      const settings = loadSettings()
      if (body.name === 'autostart') setAutostart(Boolean(body.value), settings)
      else if (body.name === 'checkUpdates') settings.checkUpdates = body.value === true
      else if (body.name === 'stats') { if (body.value) startStats(); else stopStats(); settings.statsEnabled = Boolean(body.value) }
      else throw new Error('设置项无效')
      saveSettings(settings); sendJson(response, 200, { ok: true, state: await state() }); return
    }
    sendJson(response, 404, { error: '未找到接口' })
  } catch (error) { sendJson(response, 400, { error: error.message || '操作失败' }) }
  finally { if (editingRequest) editing-- }
}

ensurePrivate()
const server = http.createServer((request, response) => handle(request, response))
server.listen(port, '127.0.0.1', async () => {
  if (process.send) {
    updating = true
    let cancelled = false
    process.once('message', async message => {
      if (message!=='abort') return
      cancelled = true
      updating = true
      try { await pauseOwned() } finally { process.exit(1) }
    })
    try {
      if (process.argv[2] === '--resume') await startEngine(process.env.MIHOMO_RESUME_PROXY!=='0')
      if (cancelled) return
      // The parent closes IPC only after accepting readiness. A late ready may still roll back.
      process.once('disconnect', () => {
        if (cancelled) return
        updateNote = '更新已完成'
        updating = false
      })
      process.send('ready')
    } catch {
      if (!cancelled) {
        try { await pauseOwned() } finally { process.exit(1) }
      }
    }
  } else if (saved.checkUpdates) {
    setTimeout(() => checkUpdates().catch(() => {}), 5000)
  }
})
const saved = loadSettings()
let proxySyncBusy = false
async function syncSystemProxy() {
  if (proxySyncBusy || updating || editing) return
  const owner = engine
  proxySyncBusy = true
  try {
    const alive = await controllerAlive()
    if (updating || editing || owner !== engine) return
    const settings = loadSettings()
    if (!engine) {
      if (!alive) stopStats()
      else if (settings.statsEnabled && !stats) startStats()
    }
    if (alive && !owner && !settings.systemProxyEnabled) {
      const mixed=readNetwork().port
      await verifyListener(mixed,owner)
      if (!updating && !editing) setSystemProxy(true,loadSettings(),mixed)
    }
    else if (!alive && !engine && (settings.systemProxyEnabled || settings.proxyBackup)) {
      setSystemProxy(false, settings)
    }
    else if (settings.proxyNotifyPending && Date.now()>=nextProxyNotification) refreshProxy(settings)
  } catch {} finally { proxySyncBusy = false }
}
// Only the helper that owns the running core schedules downloads. Skip missed intervals on wake.
setInterval(async () => {
  if (!engine || engine.killed || editing || updating || retired) return
  const due = readProfileState().refresh?.next
  if (!due || due>Date.now()) return
  editing++
  try { await refreshSubscription({action:'refresh'}) }
  catch {} finally { editing-- }
}, 30000).unref()
let proxySyncTimer = setInterval(syncSystemProxy, 1200)
syncSystemProxy()
function cleanup() {
  if (retired) return
  clearInterval(proxySyncTimer)
  try { setSystemProxy(false) } catch {}
  stopStats()
  if (engine) engine.kill()
  server.close()
}
process.on('SIGINT', () => { cleanup(); process.exit(0) })
process.on('SIGTERM', () => { cleanup(); process.exit(0) })
process.on('exit', cleanup)

module.exports = { normalize: value => String(value || '').trim() }
