'use strict'

const yaml = require('yaml')
const targets = { isp: 'ISP', residential: '住宅', ai: '🤖 AI 链路' }
const files = ['direct.yaml', ...Object.keys(targets).map(key => key + '.yaml')]
const downloads = ['domainset-download.txt', 'domainset-game-download.txt', 'non_ip-download.txt']
const ruleFiles = [...downloads, ...files]
const bypassFile = 'proxy-bypass.json'
const domainPattern = /^(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$/i
function proxyBypass({proxyBypass = []}) {
  if (!Array.isArray(proxyBypass) || proxyBypass.length > 128 ||
      !proxyBypass.every(host => typeof host === 'string' && host.length <= 253 &&
        domainPattern.test(host.replace(/^\*\./, ''))) || proxyBypass.join(';').length > 8000)
    throw new Error('系统代理绕过列表无效，只允许域名或以 *. 开头的域名')
  return proxyBypass
}
function manifest(remote) {
  const hashes = ruleFiles.map(name => [name, remote[name]===null ? null :
    require('node:crypto').createHash('sha256').update(remote[name]).digest('hex')])
  return JSON.stringify({format:'mihomo-rules-v1', files:Object.fromEntries(hashes)})
}
const directRoots = ['steamos.cloud', 'steamdeck.com', 'steamserver.net', 'steampowered.com', 'steamcommunity.com',
  'steamusercontent.com', 'steamcontent.com', 'steamstatic.com', 'valvesoftware.com', 'counter-strike.net',
  'steam-chat.com', 'steam-api.com', 'steamgames.com', 'steamchina.com', 'steam.tv', 's.team']
// YAML comments may be lost during subscription refresh. Refuse to overwrite hand edits.
const fingerprint = lines => require('node:crypto').createHash('sha256').update(JSON.stringify(lines)).digest('hex')

// Only accept domain conditions. Proxy names, guard rules and priority are local policy.
function conditions(bytes, target) {
  const data = yaml.parse(bytes.toString(), { maxAliasCount: 0, logLevel: 'silent' })
  if (!Array.isArray(data?.rules) || Object.keys(data).length !== 1 || data.rules.length % 2) {
    throw new Error('需要成对的域名和拒绝规则')
  }
  const payload = []
  for (let i = 0; i < data.rules.length; i += 2) {
    const line = data.rules[i]
    const [kind, domain] = typeof line === 'string' ? line.split(',') : []
    const test = kind + ',' + domain
    if (!['DOMAIN', 'DOMAIN-SUFFIX'].includes(kind) || !domain || domain.length > 253 ||
        !domainPattern.test(domain) ||
        line !== test + ',' + target || data.rules[i+1] !== test + ',REJECT') {
      throw new Error('域名、出口或拒绝规则无效')
    }
    payload.push(kind + ',' + domain.toLowerCase())
  }
  return [...new Set(payload)]
}

// The public file may only route Steam hosts. Never import a catch-all or a new destination.
function directDomain(line) {
  if (typeof line !== 'string') return false
  const match = /^(DOMAIN|DOMAIN-SUFFIX),([a-z0-9.-]{1,253}),DIRECT$/.exec(line)
  if (!match || !match[2].split('.').every(s => /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(s))) return false
  const host = match[2]
  return directRoots.some(base => host === base || host.endsWith('.' + base)) ||
    (match[1] === 'DOMAIN' && /^steam[a-z0-9-]+\.(akamaized\.net|akamaihd\.net)$/.test(host))
}

function mergeDirect(doc, c, bytes, changed) {
  let next
  try {
    const data = yaml.parse(bytes.toString(), {maxAliasCount:0, logLevel:'silent'})
    next = data.rules
    if (Object.keys(data).length !== 1 || !Array.isArray(next) || next.length > 128 ||
        !next.every(line => line === 'GEOSITE,steam,DIRECT' || directDomain(line)) ||
        new Set(next).size !== next.length) throw new Error()
  } catch { throw new Error('direct.yaml 格式无效或包含未经允许的直连规则') }

  // Older clients reject non-Steam entries in direct.yaml. Keep these exceptions in the signed app.
  if (next.length) next.push(
    'DOMAIN,us.download.nvidia.com,DIRECT',
    'DOMAIN-SUFFIX,download.windowsupdate.com,DIRECT',
    'DOMAIN-SUFFIX,prod.do.dsp.mp.microsoft.com,DIRECT'
  )

  const legacy = Object.hasOwn(c,'x-kit-steam')
  const managed = Object.hasOwn(c,'x-kit-direct')
  if (!legacy && !managed && !next.length) return
  const rules = doc.get('rules')
  const at = c.rules?.indexOf('RULE-SET,download,📥 下载节点') ?? -1
  if (at < 0 || !yaml.isSeq(rules) || c.rules.indexOf('RULE-SET,game-download,REJECT') <= at) {
    throw new Error('缺少标准下载规则位置，已保留原配置')
  }
  // R14 stamped the same lines with only a digest, starting at the Steam category.
  const { count, hash } = legacy
    ? { count: at - c.rules.lastIndexOf('GEOSITE,steam,DIRECT', at-1), hash: c['x-kit-steam'] }
    : managed ? c['x-kit-direct'] || {} : { count: 0 }
  const before = c.rules.slice(at-count, at)
  if ((legacy || managed) && ((legacy && managed) || !Number.isInteger(count) ||
      count < 1 || count > at || fingerprint(before) !== hash)) {
    throw new Error('直连规则已手动修改，请核对规则，已保留原配置')
  }
  // Never take ownership of identical rules the user wrote above the download sets.
  const manual = new Set(c.rules.slice(0, at-count))
  next = next.filter(line => !manual.has(line))
  if (JSON.stringify(before) === JSON.stringify(next)) return
  rules.items.splice(at-count, count, ...next.map(line => doc.createNode(line)))
  if (legacy) doc.delete('x-kit-steam')
  if (next.length) doc.set('x-kit-direct', doc.createNode({count:next.length, hash:fingerprint(next)}))
  else doc.delete('x-kit-direct')
  const added = next.filter(line => !before.includes(line))
  changed.push(next.length ? (added.length ? added : next).slice(0,3).map(line => line.split(',')[1]).join('、') +
    (next.length > 3 ? ' 等 ' + next.length + ' 条' : '') + ' → DIRECT' : '清空同步的直连规则')
}

function mergeRoutes(content, remote) {
  const doc = yaml.parseDocument(content, { logLevel: 'silent' })
  if (doc.errors.length) throw new Error('无法读取本地分流配置')
  const c = doc.toJS()
  const changed = [], skipped = []
  const rules = doc.get('rules')
  const anchor = c.rules?.indexOf('RULE-SET,game-download,REJECT') ?? -1
  let offset = anchor + 1
  for (const [key, target] of Object.entries(targets)) {
    const file = key + '.yaml', bytes = remote[file]
    const id = 'kit-' + key
    const route = 'RULE-SET,' + id + ',' + target, guard = 'RULE-SET,' + id + ',REJECT'
    const old = c['rule-providers']?.[id]
    const available = key === 'ai' ? c['proxy-groups']?.some(g => g.name === target)
      : c.proxies?.some(p => p.name === target && ['socks5', 'http'].includes(p.type) &&
        p.server && !p.server.endsWith('.invalid') && p['dialer-proxy'] === '🔗 AI 前置')
    const pair = available ? [route, guard] : [guard]
    if (old && (anchor < 0 || old.type !== 'inline' || old.behavior !== 'classical' || !Array.isArray(old.payload) ||
        pair.some((line, i) => rules?.get(offset+i) !== line))) {
      throw new Error(id + ' 规则已被手动修改，请核对配置')
    }
    // A missing optional file never deletes an installed set. Publish rules: [] to clear one.
    if (!bytes) { if (old) offset += pair.length; continue }
    let payload
    try { payload = conditions(bytes, target) }
    catch { throw new Error(file + ' 格式错误，只支持指定出口的域名规则和配对的 REJECT') }
    if (!available && payload.length) {
      skipped.push(target)
      if (old) offset += pair.length
      continue
    }
    if (JSON.stringify(old?.payload || []) !== JSON.stringify(payload)) {
      if (anchor < 0 || !yaml.isSeq(rules) || !yaml.isMap(doc.get('rule-providers'))) {
        throw new Error('缺少下载规则定位行，已保留自定义配置')
      }
      if (payload.length) {
        doc.setIn(['rule-providers', id], doc.createNode({ type: 'inline', behavior: 'classical', payload }))
        if (!old) rules.items.splice(offset, 0, ...pair.map(line => doc.createNode(line)))
      } else {
        doc.deleteIn(['rule-providers', id])
        rules.items.splice(offset, pair.length)
      }
      const sample = payload.slice(0, 3).map(line => line.split(',')[1]).join('、')
      changed.push(payload.length ? sample + (payload.length > 3 ? ' 等 ' + payload.length + ' 条' : '') + ' → ' + target : '清空 ' + target + ' 规则集')
    }
    if (payload.length) offset += pair.length
  }
  if (remote['direct.yaml'] != null) mergeDirect(doc, c, remote['direct.yaml'], changed)
  return { changed, skipped, content: changed.length ? doc.toString({ lineWidth: 0 }) : content }
}

// Keep the guard when an exit is removed, so its domains cannot silently use a single hop.
function syncExit(c, name, enabled) {
  const id = name === 'ISP' ? 'kit-isp' : 'kit-residential'
  if (c['rule-providers']?.[id]?.type !== 'inline') return
  const route = 'RULE-SET,' + id + ',' + name
  const index = c.rules.indexOf('RULE-SET,' + id + ',REJECT')
  if (index < 0) throw new Error('缺少二跳规则的拒绝保护')
  if (!enabled && c.rules[index-1] === route) c.rules.splice(index-1, 1)
  if (enabled && c.rules[index-1] !== route) c.rules.splice(index, 0, route)
}

module.exports = { files, downloads, ruleFiles, bypassFile, proxyBypass, manifest, mergeRoutes, syncExit }
