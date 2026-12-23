'use strict'

const fs = require('node:fs')
const path = require('node:path')
const net = require('node:net')
const { setTimeout: wait } = require('node:timers/promises')

const root = path.dirname(__dirname)
const privateFile = path.join(root, 'private', 'config.yaml')
const defaultOutput = path.join(root, 'reports', 'traffic-stats.json')
const maxConnections = 10000
const maxLabels = 32

function normalizeHost(value) {
  if (typeof value !== 'string') return null
  const host = value.trim().toLowerCase().replace(/\.$/, '')
  if (!host || host.length > 253 || net.isIP(host) || /\b(?:\d{1,3}\.){3}\d{1,3}\b|[\x00-\x20/\\?#@]/.test(host)) return null
  if (!/^[a-z0-9](?:[a-z0-9._-]*[a-z0-9])?$/.test(host) || host.includes('..')) return null
  return host
}

function numberValue(value) {
  const number = Number(value)
  return Number.isFinite(number) && number >= 0 ? Math.floor(number) : 0
}

function connectionKey(connection, host) {
  if (connection && connection.id !== undefined && connection.id !== null) return String(connection.id)
  const metadata = connection?.metadata || {}
  return [host, metadata.destinationPort, metadata.sourcePort, connection?.start].join('|')
}

function nodeLabel(value) {
  if(typeof value!=='string' || !/^[\p{Script=Han}\p{Regional_Indicator}\w ×·|()（）-]{1,48}$/u.test(value) ||
    /token|key|pass|secret|uuid|订阅|密码|[a-z\d_-]{20}|\d{7}/i.test(value)) return '已隐藏'
  return value
}

function ruleLabel(connection) {
  const rule=connection?.rule?.toUpperCase?.().replaceAll('-','')
  if (isUnmatched(connection)) return 'UNMATCHED'
  return /^(DOMAIN(SUFFIX|KEYWORD|REGEX|WILDCARD)?|RULESET|GEOIP|GEOSITE|IPCIDR6?|IPASN|PROCESS(NAME|PATH)|DSTPORT|NETWORK|AND|OR|NOT)$/.test(rule) ? rule : 'OTHER'
}

// dialer-proxy creates a separate Inner record. There is no shared connection ID.
function observeFronts(connections,proxies) {
  const fronts=new Map()
  for(const exit of ['ISP','住宅']) {
    const p=proxies.get(exit)
    const group=p?.['dialer-proxy']
    if(!group || !p.server || !p.port) continue
    for(const row of connections) {
      const m=row?.metadata
      if(m?.type!=='Inner' || m.network!=='tcp' || Number(m.destinationPort)!==Number(p.port) ||
        String(m.host||m.destinationIP).toLowerCase()!==String(p.server).toLowerCase() ||
        !Array.isArray(row.chains) || !row.chains.includes(group)) continue
      const leaf=row.chains[0]
      const node=proxies.get(leaf)
      const valid=node && !node['dialer-proxy'] && !row.chains.some(n=>['DIRECT','REJECT','PASS','COMPATIBLE'].includes(n))
      const prior=fronts.get(exit)
      if(!valid || (fronts.has(exit) && prior?.leaf!==leaf)) fronts.set(exit,null)
      else fronts.set(exit,{leaf,start:Math.max(prior?.start ?? 0,Date.parse(row.start))})
    }
  }
  return fronts
}

function classify(connection,proxies,fronts,prior) {
  const leaf=Array.isArray(connection.chains) ? connection.chains[0] : null
  if(leaf==='DIRECT') return {kind:'直连',exit:'DIRECT'}
  if(leaf==='REJECT' || leaf==='REJECT-DROP') return {kind:'拒绝',exit:'REJECT'}
  if(leaf==='ISP' || leaf==='住宅') {
    if(prior?.exit===leaf) return prior
    const front=fronts.get(leaf)
    const age=Date.parse(connection.start)-front?.start
    if(age>=0 && age<=30000 && connection.metadata.network==='tcp')
      return {kind:'二跳（推断）',vpn:nodeLabel(front.leaf),exit:leaf}
    return {kind:'前置未核实',exit:leaf}
  }
  const node=proxies.get(leaf)
  if(node && !node['dialer-proxy']) return {kind:'VPN 单跳',vpn:nodeLabel(leaf)}
  return {kind:'未核实'}
}

function bucket(map,key) {
  return map.has(key) || map.size<maxLabels-1 ? key : '其他'
}

function isUnmatched(connection) {
  const rule = typeof connection?.rule === 'string' ? connection.rule.trim().toUpperCase() : ''
  return !rule || rule === 'MATCH' || rule === 'UNMATCHED' || rule === 'UNKNOWN'
}

class TrafficLedger {
  constructor(proxies=[]) {
    this.proxies=new Map(proxies.map(({name,server,port,'dialer-proxy':group})=>[name,{server,port,'dialer-proxy':group}]))
    this.startedAt = new Date().toISOString()
    this.updatedAt = this.startedAt
    this.samples = 0
    this.previous = new Map()
    this.domains = new Map()
    this.evicted = 0
  }

  sample(payload) {
    const connections = Array.isArray(payload?.connections) ? payload.connections : []
    if (connections.length > maxConnections) throw new Error('连接数量超过安全上限')
    this.samples++
    this.updatedAt = new Date().toISOString()
    const active = new Map()
    const fronts=observeFronts(connections,this.proxies)
    let changed = this.samples===1
    for (const connection of connections) {
      const metadata = connection?.metadata || {}
      if(metadata.type==='Inner') continue
      const host = normalizeHost(metadata.host) || normalizeHost(metadata.sniffHost)
      if (!host) continue
      const key = connectionKey(connection, host)
      const download = numberValue(connection.download ?? connection.downloadTotal)
      const upload = numberValue(connection.upload ?? connection.uploadTotal)
      const prior = active.get(key) || this.previous.get(key)
      const previous = prior?.host===host ? prior : null
      const deltaDownload = previous ? Math.max(0, download - previous.download) : 0
      const deltaUpload = previous ? Math.max(0, upload - previous.upload) : 0
      const record = this.domains.get(host) || {
        host, download: 0, upload: 0, connections: 0, unmatchedConnections: 0,
        rules: new Map(), routes: new Map(), firstSeen: this.updatedAt, lastSeen: this.updatedAt
      }
      record.download += deltaDownload
      record.upload += deltaUpload
      record.lastSeen = this.updatedAt
      const label = bucket(record.rules,ruleLabel(connection))
      const path=classify(connection,this.proxies,fronts,previous?.path)
      const route=[path.vpn,path.exit].filter(Boolean).join(' → ') || path.kind
      const routeKey=bucket(record.routes,path.kind+'|'+route)
      record.rules.set(label, (record.rules.get(label) || 0) + 1)
      const routeRecord = record.routes.get(routeKey) || {
        ...(routeKey==='其他'?{route:'其他',kind:'其他'}:{route,...path}), connections: 0, download: 0, upload: 0
      }
      const routes = previous?.routes || new Set()
      if (!routes.has(routeKey)) { routeRecord.connections++; routes.add(routeKey) }
      if (!previous || deltaDownload || deltaUpload || previous.routeKey!==routeKey || previous.label!==label) changed=true
      active.set(key, {host, download, upload, routes, routeKey, label, path})
      routeRecord.download += deltaDownload
      routeRecord.upload += deltaUpload
      record.routes.set(routeKey, routeRecord)
      if (!previous) {
        record.connections++
        if (isUnmatched(connection)) record.unmatchedConnections++
      }
      this.domains.delete(host)
      this.domains.set(host, record)
    }
    // Keep at least one whole active snapshot, then evict the least recently seen domains.
    while (this.domains.size>maxConnections) {
      this.domains.delete(this.domains.keys().next().value)
      this.evicted++
    }
    if (active.size!==this.previous.size) changed=true
    this.previous = active
    return changed
  }

  report() {
    const domains = [...this.domains.values()].map(record => ({
      host: record.host,
      download: record.download,
      upload: record.upload,
      total: record.download + record.upload,
      connections: record.connections,
      unmatchedConnections: record.unmatchedConnections,
      rules: [...record.rules.entries()].sort((a, b) => b[1] - a[1]).map(([rule, count]) => ({ rule, count })),
      routes: [...record.routes.values()].sort((a, b) => (b.download + b.upload) - (a.download + a.upload) || b.connections - a.connections),
      firstSeen: record.firstSeen,
      lastSeen: record.lastSeen
    })).sort((a, b) => b.total - a.total || b.connections - a.connections || a.host.localeCompare(b.host))
    return {
      version: 3,
      startedAt: this.startedAt,
      updatedAt: this.updatedAt,
      samples: this.samples,
      evicted: this.evicted,
      domains,
      unmatched: domains.filter(domain => domain.unmatchedConnections > 0)
    }
  }
}

// Legacy reports may contain whole URLs, credentials and IP rule payloads.
function panelReport(report) {
  const domains=[]
  for(const item of report.domains || []) {
    const host=normalizeHost(item.host)
    if(!host) continue
    const routes=[]
    if(report.version===3) for(const r of (item.routes||[]).slice(0,maxLabels)) {
      const kind=['二跳（推断）','前置未核实','VPN 单跳','直连','拒绝','其他'].includes(r.kind)?r.kind:'未核实'
      const exit=['ISP','住宅','DIRECT','REJECT'].includes(r.exit)?r.exit:undefined
      routes.push({kind,exit,vpn:r.vpn?nodeLabel(r.vpn):undefined,connections:numberValue(r.connections),
        download:numberValue(r.download),upload:numberValue(r.upload)})
    }
    domains.push({host,routes,total:numberValue(item.total),connections:numberValue(item.connections),
      unmatchedConnections:numberValue(item.unmatchedConnections)})
  }
  return {domains, samples:numberValue(report.samples), evicted:numberValue(report.evicted),
    legacy:report.version!==3, unmatched:domains.filter(d=>d.unmatchedConnections).map(d=>d.host)}
}

function parseArgs(argv) {
  const result = { interval: 5, duration: 300, once: false }
  for (let i = 0; i < argv.length; i++) {
    const value = argv[i]
    if (value === '--once') result.once = true
    else if (value === '--controller') result.controller = argv[++i]
    else if (value === '--output') result.output = argv[++i]
    else if (value === '--interval') result.interval = Number(argv[++i])
    else if (value === '--duration') result.duration = Number(argv[++i])
    else if (value === '--help') result.help = true
    else throw new Error(`未知参数：${value}`)
  }
  if (!Number.isFinite(result.interval) || result.interval < 1 || result.interval > 3600) throw new Error('采样间隔需在 1 到 3600 秒之间')
  if (!Number.isFinite(result.duration) || result.duration < 0) throw new Error('持续时间不能小于 0')
  return result
}

function controllerUrl(value) {
  const url = new URL(value || process.env.MIHOMO_CONTROLLER || 'http://127.0.0.1:19091')
  if (url.protocol !== 'http:' || !['127.0.0.1', 'localhost', '::1'].includes(url.hostname)) {
    throw new Error('统计工具只允许访问本机 HTTP 控制器')
  }
  url.pathname = ''
  url.search = ''
  url.hash = ''
  return url.toString().replace(/\/$/, '')
}

function readSecret(text = fs.existsSync(privateFile) ? fs.readFileSync(privateFile, 'utf8') : '') {
  return /^secret:[ \t]*(["']?)([^\s#'"]+)\1(?:[ \t]+#.*)?[ \t]*$/mi.exec(text)?.[2] || ''
}

async function readConnections(base, secret) {
  const controller = new AbortController()
  const timer = setTimeout(() => controller.abort(), 3000)
  try {
    const response = await fetch(`${base}/connections`, {
      headers: { Authorization: `Bearer ${secret}` },
      signal: controller.signal
    })
    if (!response.ok) throw new Error(`控制器返回 HTTP ${response.status}`)
    return response.json()
  } finally {
    clearTimeout(timer)
  }
}

function saveReport(file, report) {
  fs.mkdirSync(path.dirname(file), { recursive: true })
  const temp = `${file}.${process.pid}.tmp`
  fs.writeFileSync(temp, `${JSON.stringify(report, null, 2)}\n`, { flag: 'w' })
  fs.renameSync(temp, file)
}

async function main() {
  const args = parseArgs(process.argv.slice(2))
  if (args.help) {
    console.log('用法：node stats.cjs [--once] [--interval 秒] [--duration 秒] [--output 文件]')
    return
  }
  const secret = process.env.MIHOMO_SECRET || readSecret()
  if (!secret || /[\r\n]/.test(secret)) throw new Error('未找到控制器密钥。请先导入配置，或在当前 PowerShell 会话设置 MIHOMO_SECRET')
  const base = controllerUrl(args.controller)
  const output = args.output ? path.resolve(args.output) : defaultOutput
  const config=fs.existsSync(privateFile) && !args.controller && !process.env.MIHOMO_CONTROLLER ?
    require('yaml').parse(fs.readFileSync(privateFile,'utf8'),{logLevel:'silent'}) : null
  const ledger = new TrafficLedger(config?.proxies)
  const end = args.once ? Date.now() : (args.duration === 0 ? Infinity : Date.now() + args.duration * 1000)
  let failures = 0
  let pending = false
  console.log(`只读统计已启动：${base}/connections`)
  do {
    try {
      pending = ledger.sample(await readConnections(base, secret)) || pending
      failures = 0
      if (pending) {
        const report = ledger.report()
        saveReport(output, report)
        pending = false
        process.stdout.write(`\r采样 ${ledger.samples} 次，域名 ${ledger.domains.size} 个，未命中 ${report.unmatched.length} 个`)
      }
    } catch (error) {
      failures++
      if (args.once || (failures >= 3 && ledger.samples === 0)) throw error
      console.error(`\n本次采样失败：${error.message}`)
    }
    if (args.once || Date.now() >= end) break
    await wait(args.interval * 1000)
  } while (Date.now() <= end)
  if (pending || (!args.once && args.duration>0 && ledger.samples)) saveReport(output, ledger.report())
  console.log(`\n报告已写入：${output}`)
}

if (require.main === module) main().catch(error => {
  console.error(`统计未完成：${error.message}`)
  process.exitCode = 1
})

module.exports = { TrafficLedger, normalizeHost, isUnmatched, ruleLabel, parseArgs, readSecret, panelReport }
