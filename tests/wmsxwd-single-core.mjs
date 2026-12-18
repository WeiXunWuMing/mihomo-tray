// Opt-in Windows acceptance test. Only GET /rules on the running app; no real proxy credentials.
import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { randomUUID } from 'node:crypto'
import { once } from 'node:events'
import { copyFileSync, mkdtempSync, realpathSync, rmSync } from 'node:fs'
import { createServer, connect } from 'node:net'
import { tmpdir } from 'node:os'
import { join, basename, dirname } from 'node:path'
import { setTimeout as wait } from 'node:timers/promises'

assert.equal(process.platform, 'win32')
assert(!process.execArgv.includes('--use-env-proxy') && process.env.NODE_USE_ENV_PROXY !== '1'
  && !process.env.NODE_OPTIONS?.includes('--use-env-proxy'), 'Use direct loopback HTTP')
const ip = '127.0.0.1'
const home = join(process.env.APPDATA, 'com.wmsxwd.app')
const controller = Number(process.argv[2])
assert(Number.isInteger(controller) && controller > 0 && controller < 65536, 'Pass the WMSXWD controller port')
const token = randomUUID()
async function read(port, name) {
  const res = await fetch('http://' + ip + ':' + port + '/' + name, {
    headers: port === controller ? {} : { Authorization: 'Bearer ' + token },
    redirect: 'error', signal: AbortSignal.timeout(2000)
  })
  assert.equal(res.status, 200)
  return res.json()
}

// Reproduce the rule order only. The API omits no-resolve, so suppress DNS for IP tests.
const { rules } = await read(controller, 'rules')
const names = { DomainSuffix: 'DOMAIN-SUFFIX', DomainKeyword: 'DOMAIN-KEYWORD', IPCIDR: 'IP-CIDR',
  RuleSet: 'RULE-SET', GeoIP: 'GEOIP', Match: 'MATCH' }
const sets = ['geoip-cn', 'geosite-cn', 'geosite-category-ads-all']
const base = rules.map(({ type, payload, proxy, extra }) => {
  assert(typeof proxy === 'string' && typeof payload === 'string')
  assert(Object.hasOwn(names, type) && !extra?.disabled && !/[,\r\n]/.test(payload + proxy))
  if (type === 'RuleSet') assert(sets.includes(payload))
  const noDNS = ['IPCIDR', 'GeoIP'].includes(type) || payload === 'geoip-cn'
  // Even if a probe unexpectedly hits a direct rule, keep the test offline.
  return [names[type], payload, proxy === 'DIRECT' ? 'REJECT' : proxy, noDNS && 'no-resolve'].filter(Boolean).join(',')
})
const groups = [...new Set(rules.map(r => r.proxy))].filter(g => !['DIRECT', 'REJECT', 'PROXY'].includes(g))
const at = rules.findIndex(r => r.payload === 'openai.com')
assert.equal(rules.at(-1).type, 'Match')
assert(at >= 0 && rules.slice(0, at).every(r => ['DIRECT', 'REJECT'].includes(r.proxy)))

const root = mkdtempSync(join(tmpdir(), 'dock-proof-'))
const exe = join(root, 'isolated-' + randomUUID() + '.exe')
const servers = []
async function listen(handler) {
  const s = createServer(handler).listen(0, ip)
  servers.push(s)
  await once(s, 'listening')
  return s.address().port
}

// A mock VPN accepts CONNECT and impersonates the requested second hop on that same stream.
// It never dials the requested destination. A direct connection to either proxy fails the test.
const trace = []
let leaks = 0
const trap = () => listen(s => { leaks++; s.destroy() })
let broken = false
function vpn(label) {
  return listen(s => {
    s.on('error', () => {})
    s.setTimeout(4000, () => s.destroy())
    let pending = '', second, stage = 0
    s.on('data', chunk => {
      pending += chunk.toString('latin1')
      if (pending === 'ping') return s.end('proof')
      if (second === 'ISP') {
        // SOCKS5 authentication, then domain CONNECT. A stage waits for its complete frame.
        if (stage < 2) {
          const expected = stage === 0 ? '\x05\x01\x02' : '\x01\x03ISP\x05dummy'
          if (pending.length < expected.length) return
          if (pending !== expected) return s.destroy()
          pending = ''
          return s.write(Buffer.from(stage++ ? [1, 0] : [5, 2]))
        }
        if (pending.length < 5 || pending.length < pending.charCodeAt(4) + 7) return
        if (!pending.startsWith('\x05\x01\x00\x03')) return s.destroy()
        const port = Buffer.from(pending.slice(-2), 'latin1').readUInt16BE()
        trace.push([label, second, pending.slice(5, -2) + ':' + port])
        second = undefined
        pending = ''
        return s.write(Buffer.from([5, 0, 0, 1, 127, 0, 0, 1, 0, 0]))
      }
      if (!pending.includes('\r\n\r\n')) return
      const [, target] = /^CONNECT (\S+) HTTP/.exec(pending) || []
      const auth = /^Proxy-Authorization: Basic (\S+)/im.exec(pending)?.[1]
      if (auth !== (second ? Buffer.from(second + ':dummy').toString('base64') : undefined)) leaks++
      trace.push([label, second, target])
      pending = ''
      if (broken) return s.end('HTTP/1.1 502 Failed\r\n\r\n')
      second = target === ip + ':' + isp ? 'ISP' : target === ip + ':' + res ? 'Home' : undefined
      s.write('HTTP/1.1 200 OK\r\n\r\n')
    })
  })
}

let isp, res
async function probe(port, host, expected, destPort = 443, stripped = false) {
  trace.length = 0
  const s = connect(port, ip)
  // Allow the core to exhaust its retries. A local timeout must not count as a block.
  s.setTimeout(15000, () => s.destroy(new Error('Probe timed out')))
  const dest = host + ':' + destPort
  let result = ''
  try {
    s.write('CONNECT ' + dest + ' HTTP/1.1\r\nHost: ' + dest + '\r\n\r\n')
    for await (const data of s) {
      result += data
      if (result.endsWith('\r\n\r\n')) s.write('ping')
      if (result.endsWith('proof')) break
    }
  } catch (e) {
    if ((!broken && !stripped) || !['ECONNRESET', 'ERR_STREAM_PREMATURE_CLOSE'].includes(e.code)) throw e
  } finally { s.destroy() }
  const chain = expected ? [[node, undefined, ip + ':' + (expected === 'ISP' ? isp : res)]] : []
  if (!broken) chain.push([node, expected, dest])
  if (stripped) {
    assert(leaks > 0 && !trace.length && !result.endsWith('proof'))
    console.log('Missing dialer-proxy: direct connection caught by local trap')
    return
  }
  assert.equal(leaks, 0)
  assert.equal(result.endsWith('proof'), !broken, host)
  if (broken) {
    assert(trace.length >= 1)
    for (const attempt of trace) assert.deepEqual(attempt, chain[0])
  } else assert.deepEqual(trace, chain)
  console.log(host, destPort, '->', node, expected ?? 'original', broken ? 'blocked' : 'verified')
}

// Small fixture for testing precedence, not an export of the whole Dock catalog.
const addition = ['chatgpt.com', 'openai.com', 'gemini.google.com'].map(domain => {
  const exceptions = domain === 'openai.com' ? ['download', 'downloads', 'desktop-release']
    : domain === 'chatgpt.com' ? ['download', 'downloads'] : []
  const guards = exceptions.map(d => ',(NOT,((DOMAIN-SUFFIX,' + d + '.' + domain + ')))').join('')
  return 'AND,((NETWORK,TCP),(DST-PORT,443),(DOMAIN-SUFFIX,' + domain + ')' + guards +
    '),Dock-' + (domain === 'gemini.google.com' ? 'Home' : 'ISP')
})
let node = 'A'
async function trial(order, proxies) {
  const port = await trap(), api = await trap()
  const merged = [...base]
  // Even just before MATCH is too late if an earlier AI rule already matched.
  if (order !== 'original') merged.splice(order === 'late' ? base.length - 1 : at, 0, ...addition)
  const config = {
    mode: 'rule', 'allow-lan': false, 'mixed-port': port, 'external-controller': ip + ':' + api,
    secret: token, 'log-level': 'warning', 'geo-auto-update': false, 'find-process-mode': 'off',
    tun: { enable: false, 'auto-route': false }, dns: { enable: false },
    profile: { 'store-selected': false }, 'geodata-mode': false,
    proxies: order === 'original' ? proxies.slice(0, 2) : proxies,
    'proxy-groups': [{ name: 'PROXY', type: 'select', proxies: node === 'A' ? ['A', 'B'] : ['B', 'A'] },
      ...groups.map(name => ({ name, type: 'select', proxies: ['PROXY'] }))],
    'rule-providers': Object.fromEntries(sets.map(name => [name, { type: 'file', format: 'mrs',
      behavior: name === 'geoip-cn' ? 'ipcidr' : 'domain', path: './' + name + '.mrs' }])),
    rules: merged
  }
  for (const s of servers.splice(-2)) s.close()
  const child = spawn(exe, ['-d', root, '-f', '-'], { cwd: root, windowsHide: true,
    env: { SystemRoot: process.env.SystemRoot, TEMP: root, TMP: root, USERPROFILE: root },
    stdio: ['pipe', 'ignore', 'ignore'] })
  child.stdin.on('error', () => {})
  const done = once(child, 'close')
  const stop = () => { if (child.exitCode === null && !child.killed) child.kill() }
  process.once('exit', stop)
  child.stdin.end(JSON.stringify(config))
  try {
    for (let n = 0; ; n++) {
      if (child.exitCode !== null || n === 80) throw Error('Isolated startup failed, exit code ' + child.exitCode)
      try { if ((await read(api, 'configs'))['mixed-port'] === port) break } catch {}
      await wait(50)
    }
    const loaded = (await read(api, 'rules')).rules
    assert.equal(loaded.length, merged.length)
    console.log((await read(api, 'version')).version, order, loaded.length, 'rules')
    if (order === 'stripped') {
      await probe(port, 'chatgpt.com', 'ISP', 443, true)
      return
    }
    await probe(port, 'chatgpt.com', order === 'prepend' ? 'ISP' : undefined)
    if (order === 'prepend') {
      await probe(port, 'api.openai.com', 'ISP')
      await probe(port, 'gemini.google.com', 'Home')
      await probe(port, 'downloads.chatgpt.com')
      await probe(port, 'desktop-release.openai.com')
      await probe(port, 'claude.ai')
      await probe(port, 'www.google.com')
      await probe(port, 'chatgpt.com', undefined, 8443)
      broken = true
      await probe(port, 'chatgpt.com', 'ISP')
      broken = false
    }
  } finally {
    process.off('exit', stop)
    stop()
    await done
  }
}

try {
  copyFileSync(join(home, 'engines', 'mihomo.exe'), exe)
  for (const file of [...sets.map(s => s + '.mrs'), 'geoip.metadb'])
    copyFileSync(join(home, 'mihomo', file), join(root, file))
  isp = await trap()
  res = await trap()
  const proxy = (name, port) => ({ name, port, type: 'http', server: ip })
  const exit = (name, port) => ({ ...proxy('Dock-' + name, port), 'dialer-proxy': 'PROXY',
    type: name === 'ISP' ? 'socks5' : 'http', username: name, password: 'dummy' })
  const proxies = [proxy('A', await vpn('A')), proxy('B', await vpn('B')), exit('ISP', isp), exit('Home', res)]
  await trial('late', proxies)
  await trial('prepend', proxies)
  node = 'B'
  await trial('prepend', proxies)
  await trial('original', proxies)
  delete proxies[2]['dialer-proxy']
  await trial('stripped', proxies)
} finally {
  for (const s of servers) s.close()
  const full = realpathSync(root)
  assert(dirname(full) === realpathSync(tmpdir()) && basename(full) === basename(root))
  rmSync(root, { recursive: true, force: true, maxRetries: 4 })
}
