'use strict'
const fs = require('node:fs')
const path = require('node:path')
const crypto = require('node:crypto')
const https = require('node:https')
const { gunzipSync } = require('node:zlib')
const { spawnSync } = require('node:child_process')
const yaml = require('yaml')

const root = path.dirname(__dirname)
const base = 'https://github.com/WeiXunWuMing/mihomo-tray/releases/'
const hosts = new Set(['github.com', 'release-assets.githubusercontent.com', 'objects.githubusercontent.com'])
const channels = { software: ['app', 'launcher'], core: ['mihomo', 'zashboard'] }
const appFiles = ['Mihomo.cmd', 'Panel.cmd', 'RepairSecret.cmd', 'Start.cmd', '使用说明.txt',
  ...['control.cjs', 'import.cjs', 'manage.ps1', 'routes.cjs', 'stats.cjs', 'template.yaml',
     'panel-extension.js', 'updates.cjs', 'install-panel-extension.ps1'].map(n => 'tools/' + n)]
const hash = bytes => crypto.createHash('sha256').update(bytes).digest('hex')
const read = f => fs.readFileSync(path.join(root, f))
const installed = () => JSON.parse(read('tools/versions.json'))
const check = (ok, msg = '更新包校验失败') => { if (!ok) throw new Error(msg) }
const publicKey = read('tools/update.pub')
const dist = 'zashboard/dist/'
function allowed(kind, name) {
  if (kind === 'app') return appFiles.includes(name)
  if (kind === 'launcher') return name === 'MihomoLauncher.exe'
  if (kind === 'mihomo') return name === 'mihomo.exe'
  return kind === 'zashboard' && name !== dist + 'mihomo-control.js' &&
    /^zashboard\/dist\/(?:assets\/)?[a-zA-Z0-9_-][\w.-]*\.(?:html|js|css|md|png|svg|ico|jpg|webp|webmanifest|ttf|woff2)$/.test(name)
}

function verifySigned(bytes, key = publicKey) {
  const { payload, signature } = JSON.parse(bytes)
  check(typeof payload === 'string' && crypto.verify(null, Buffer.from(payload), key, Buffer.from(signature, 'base64')), '版本签名验证失败')
  return payload
}
function ruleSequence(rev, payload) {
  return Buffer.from('mihomo-rules-v2\n'+rev+'\n'+payload)
}
// Older clients compare the entire v1 payload byte-for-byte. Bind the extension to the same revision and files.
function bypassSequence(rev, payload, proxyBypass) {
  return Buffer.from('mihomo-rules-v3\n'+rev+'\n'+payload+'\n'+JSON.stringify(proxyBypass))
}
function verifyRules(bytes, remote, key = publicKey) {
  let payload,rev,data,bypassDigest
  try {
    payload = verifySigned(bytes, key)
    data=JSON.parse(bytes)
    rev=data.rev
    check(Number.isSafeInteger(rev) && rev>0 &&
      crypto.verify(null,ruleSequence(rev,payload),key,Buffer.from(data.sequenceSignature,'base64')))
    // Revision 4 was the last legacy manifest. Never accept a stripped extension on newer ones.
    if (rev > 4 || Object.hasOwn(data,'proxyBypass')) {
      const sequence=bypassSequence(rev,payload,data.proxyBypass)
      check(crypto.verify(null,sequence,key,Buffer.from(data.bypassSignature,'base64')))
      bypassDigest=hash(sequence)
    }
  }
  catch { throw new Error('规则清单签名验证失败，未应用更新') }
  if (remote) check(payload===require('./routes.cjs').manifest(remote),'规则与签名清单不一致，未应用更新，请稍后重试')
  return {rev,digest:hash(payload),bypassDigest,proxyBypass:require('./routes.cjs').proxyBypass(data)}
}
function verify(bytes, key = publicKey) {
  const data = JSON.parse(verifySigned(bytes, key))
  check(data.format === 1 && Number.isSafeInteger(data.release) && data.release >= 10 && typeof data.notes === 'string')
  if (data.components) {
    data.legacyItems=data.items
    data.items=data.components
  }
  for (const kind of Object.values(channels).flat()) {
    const item = data.items[kind]
    if(item.tag!==undefined) check(/^v\d+\.\d+\.\d+$/.test(item.tag))
    check(Number.isSafeInteger(item.rev) && item.rev >= 10 && item.rev <= data.release &&
      /^[a-f0-9]{64}$/.test(item.sha) && Number.isSafeInteger(item.size) && item.size > 0 && item.size <= 64*1024*1024 &&
      typeof item.version === 'string' && item.version.length <= 60)
  }
  return data
}
function changes(data, local, channel) {
  check(Object.hasOwn(channels, channel))
  return channels[channel].filter(k => data.items[k].rev > local[k].rev && data.items[k].sha !== local[k].sha)
}

function get(url, agent, limit, signal, hops = 0) {
  return new Promise((resolve, reject) => {
    check(hops <= 5 && url.protocol === 'https:' && hosts.has(url.hostname) && !url.port && !url.username && !url.password)
    const req = https.get(url, { signal, agent, rejectUnauthorized:true, headers:{'User-Agent':'Mihomo-Standalone', 'Cache-Control':'no-cache'} }, res => {
      res.on('error', reject)
      if ([301,302,303,307,308].includes(res.statusCode) && res.headers.location) {
        res.resume()
        try { resolve(get(new URL(res.headers.location, url), agent, limit, signal, hops+1)) } catch (e) { reject(e) }
        return
      }
      if (res.statusCode !== 200) { res.resume(); reject(new Error('GitHub HTTP ' + res.statusCode)); return }
      let n = 0
      const chunks = []
      res.on('data', b => {
        n += b.length
        if (n > limit) res.destroy(new Error('更新包超过允许大小'))
        else chunks.push(b)
      })
      res.on('end', () => resolve(Buffer.concat(chunks)))
    })
    req.on('error', reject)
  })
}
async function download(file, limit, port) {
  const agent = new https.Agent({ proxyEnv: port ? {HTTPS_PROXY:'http://127.0.0.1:' + port} : undefined })
  try {
    return await get(new URL(base+file), agent, limit, AbortSignal.timeout(file.includes('manifest') ? 20000 : 120000))
  } catch (e) {
    throw new Error(/^GitHub HTTP \d+$/.test(e.message) ? e.message : '下载失败，请检查 GitHub 连接后重试')
  } finally { agent.destroy() }
}

function unpack(kind, bytes, item) {
  check(bytes.length === item.size && hash(bytes) === item.sha)
  const packed = JSON.parse(gunzipSync(bytes, { maxOutputLength: 128*1024*1024 }))
  const files = new Map(), names = new Set()
  for (const [name, content] of Object.entries(packed)) {
    check(allowed(kind, name) && !names.has(name.toLowerCase()) && typeof content === 'string')
    names.add(name.toLowerCase())
    files.set(name, Buffer.from(content, 'base64'))
  }
  check(files.size > 0)
  if (kind === 'app') check(appFiles.every(n => files.has(n)))
  if (kind === 'mihomo') check(hash(files.get('mihomo.exe')) === item.coreHash)
  if (kind === 'zashboard') check(files.has(dist+'index.html'))
  return files
}

let latest
async function inspect(port) {
  latest = null
  const bytes = await download('latest/download/manifest.json', 128*1024, port)
  const data = verify(bytes)
  latest = { data, bytes, id:hash(bytes), time:Date.now() }
  return status()
}
function status() {
  const local = installed()
  const result = { local, available:{} }
  if (latest && Date.now()-latest.time < 30*60*1000) {
    result.id = latest.id
    result.remote = latest.data.items
    result.notes = latest.data.notes
    for (const c of Object.keys(channels)) result.available[c] = changes(latest.data, local, c)
  }
  return result
}
async function prepare(channel, id, port) {
  const current = status()
  check(current.id && current.id === id && Object.hasOwn(channels, channel) && current.available[channel].length, '请重新检查更新')
  const files = new Map()
  if (current.available[channel].includes('mihomo')) files.set('tools/core-receipt.json',latest.bytes)
  for (const k of current.available[channel]) {
    const item = current.remote[k]
    const bytes = await download('download/'+(item.tag || 'R'+item.rev)+'/'+k+'.gz', item.size, port)
    for (const [name, b] of unpack(k, bytes, item)) files.set(name, b)
    current.local[k] = item
  }
  files.set('tools/versions.json', Buffer.from(JSON.stringify(current.local, null, 2)))
  if (files.has('tools/panel-extension.js') || files.has(dist+'index.html')) {
    const ext = files.get('tools/panel-extension.js') || read('tools/panel-extension.js')
    const html = (files.get(dist+'index.html') || read(dist+'index.html')).toString()
    check(html.includes('</body>'))
    const tag = '<script src="./mihomo-control.js?v='+hash(ext).slice(0,12).toUpperCase()+'"></script>'
    files.set(dist+'index.html', Buffer.from(html.replace(/<script\s+src="\.\/mihomo-control\.js(?:\?[^" ]*)?"\s*><\/script>/g,'').replace('</body>', tag+'</body>')))
    files.set(dist+'mihomo-control.js', ext)
  }
  return files
}

function migrate(content, template) {
  const doc = yaml.parseDocument(content, {logLevel:'silent'})
  check(!doc.errors.length && yaml.isMap(doc.contents), '无法读取本地配置')
  if (doc.has('sniffer')) return content
  doc.set('sniffer', yaml.parse(template).sniffer)
  return doc.toString({lineWidth:0})
}

function safePath(dir, name) {
  let file = dir
  for (const part of name.split('/')) {
    check(part && !/[\\:]/.test(part) && !['.', '..'].includes(part))
    file = path.join(file, part)
    check(!fs.lstatSync(file, {throwIfNoEntry:false})?.isSymbolicLink(), '安装目录包含链接，已取消更新')
  }
  return file
}
function atomic(file, bytes) {
  const tmp = file+'.'+crypto.randomUUID()+'.tmp'
  fs.mkdirSync(path.dirname(file), {recursive:true})
  try {
    fs.writeFileSync(tmp, bytes, {flag:'wx'})
    fs.renameSync(tmp, file)
  } finally { if (fs.existsSync(tmp)) fs.unlinkSync(tmp) }
}
function validate(dir) {
  const file = path.join(dir,'private/config.yaml')
  if (fs.existsSync(file)) {
    const result = spawnSync(path.join(dir,'mihomo.exe'), ['-t','-d',dir,'-f',file],
      {cwd:dir, windowsHide:true, stdio:'ignore', timeout:20000})
    check(result.status === 0, '内核未通过本地配置校验')
  }
}
function migration(dir, files) {
  const file = safePath(dir,'private/config.yaml')
  if (!fs.existsSync(file)) return
  const previous = fs.readFileSync(file,'utf8')
  const next = migrate(previous, (files.get('tools/template.yaml') || read('tools/template.yaml')).toString())
  if (previous !== next) files.set('private/config.yaml', Buffer.from(next))
}

// Keep originals until both the new helper and the user's engine have started.
async function install(files, resume, dir = root, test = validate) {
  const backup = safePath(dir,'private/upgrade-'+crypto.randomUUID())
  fs.mkdirSync(backup)
  const changed = []
  try {
    for (const [name, bytes] of files) {
      const file = safePath(dir,name)
      const old = fs.existsSync(file) ? fs.readFileSync(file) : null
      if (old?.equals(bytes)) continue
      if (old) atomic(path.join(backup,name),old)
      atomic(file,bytes)
      changed.push({name, existed:old !== null})
      check(hash(fs.readFileSync(file)) === hash(bytes))
    }
    test(dir)
    await resume()
  } catch (error) {
    let failed = false
    for (const {name,existed} of changed.reverse()) {
      try {
        const file = safePath(dir,name)
        if (existed) atomic(file,fs.readFileSync(path.join(backup,name)))
        else fs.unlinkSync(file)
      } catch { failed = true }
    }
    check(!failed,'回滚不完整，请从 private 目录的 upgrade 备份恢复')
    throw new Error('更新失败，文件已回滚')
  }
  // Only discard the previous backup we created, never a user directory.
  try {
    const marker = safePath(dir,'private/last-upgrade.txt')
    const prior = fs.existsSync(marker) ? fs.readFileSync(marker,'utf8') : ''
    atomic(marker, path.basename(backup))
    if (/^upgrade-[a-f0-9-]{36}$/.test(prior) && prior !== path.basename(backup)) {
      const previous = safePath(dir,'private/'+prior)
      if (fs.existsSync(previous) && fs.realpathSync(previous) === path.join(fs.realpathSync(dir),'private',prior))
        fs.rmSync(previous, {recursive:true})
    }
  } catch {}
}

if (require.main === module) {
  const files = new Map()
  const marker = path.join(root,'private','migrated-r10')
  const expected = verify(read('tools/core-receipt.json')).items.mihomo.coreHash
  check(hash(read('mihomo.exe')) === expected, '内核校验失败')
  if (process.argv[2]==='verify') console.log('Mihomo 内核与发布签名中的摘要一致')
  if (process.argv[2] === 'migrate' && !fs.existsSync(marker)) {
    migration(root, files)
    const work = files.size ? install(files, () => {}) : Promise.resolve()
    work.then(() => atomic(marker,'10')).catch(() => { process.exitCode = 1 })
  }
}
module.exports = { appFiles, allowed, hash, verify, ruleSequence, bypassSequence, verifyRules, changes, unpack, inspect, status, prepare, migrate, install }
