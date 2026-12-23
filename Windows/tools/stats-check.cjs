'use strict'

const assert = require('node:assert/strict')
const { TrafficLedger, normalizeHost, isUnmatched, readSecret } = require('./stats.cjs')
for (const value of ['mock',"'mock'",'"mock"']) assert.equal(readSecret('secret: '+value+' # local\r\n'),'mock')
assert.equal(readSecret('secret: "mock\n'),'')

assert.equal(normalizeHost('ChatGPT.COM.'), 'chatgpt.com')
assert.equal(normalizeHost('https://chatgpt.com/path'), null)
assert.equal(normalizeHost('192.0.2.1'), null)
assert.equal(isUnmatched({ rule: 'MATCH' }), true)
assert.equal(isUnmatched({ rule: 'DOMAIN-SUFFIX', rulePayload: 'openai.com' }), false)

const ledger = new TrafficLedger()
ledger.sample({ connections: [
  { id: 'a', metadata: { host: 'chatgpt.com' }, chains: ['VPN 节点', 'ISP'], download: 100, upload: 20, rule: 'MATCH' },
  { id: 'b', metadata: { host: 'api.openai.com' }, download: 10, upload: 3, rule: 'DOMAIN-SUFFIX', rulePayload: 'openai.com' },
  { id: 'ip', metadata: { host: '192.0.2.1', sniffHost: 'https://invalid.example/path' }, download: 999, upload: 999, rule: 'MATCH' },
  { id: 'sniff', metadata: { host: '', sniffHost: 'IPv4.icanhazip.com.' }, download: 5, rule: 'RuleSet', chains: ['ISP'] }
] })
ledger.sample({ connections: [
  { id: 'a', metadata: { host: 'chatgpt.com' }, download: 150, upload: 25, rule: 'MATCH' },
  { id: 'b', metadata: { host: 'api.openai.com', sniffHost: 'other.example' }, download: 30, upload: 8, rule: 'DOMAIN-SUFFIX', rulePayload: 'openai.com' },
  { id: 'sniff', metadata: { host: '192.0.2.2', sniffHost: 'ipv4.icanhazip.com' }, download: 35, rule: 'RuleSet', chains: ['ISP'] }
] })
const report = ledger.report()
const chatgpt = report.domains.find(domain => domain.host === 'chatgpt.com')
const api = report.domains.find(domain => domain.host === 'api.openai.com')
assert.deepEqual([chatgpt.download, chatgpt.upload, chatgpt.unmatchedConnections], [50, 5, 1])
assert.deepEqual([api.download, api.upload, api.unmatchedConnections], [20, 5, 0])
assert.deepEqual(report.unmatched.map(domain => domain.host), ['chatgpt.com'])
assert.equal(report.domains.some(domain => domain.host === '192.0.2.1'), false)
assert.equal(chatgpt.routes.some(route => route.route === 'VPN 节点 -> ISP'), true)
const sniffed = report.domains.find(domain => domain.host === 'ipv4.icanhazip.com')
assert.deepEqual([sniffed.connections, sniffed.download, sniffed.routes[0].route], [1, 30, 'ISP'])
assert.equal(report.domains.length, 3)
ledger.sample({connections:[]})
assert.equal(ledger.previous.size,0)
assert.deepEqual(ledger.report().domains,report.domains)
for (let i=0;i<10000;i++) ledger.sample({connections:[{id:i,metadata:{host:'example.test'},chains:['ISP']}]})
assert.equal(ledger.previous.size,1)
assert.equal(ledger.report().domains.find(d=>d.host==='example.test').connections,10000)
assert.equal(ledger.counted?.size || 0,0)
assert.equal(ledger.countedRoutes?.size || 0,0)
const bounded=new TrafficLedger()
assert.equal(bounded.sample({connections:[]}),true)
assert.equal(bounded.sample({connections:[]}),false)
const row={id:'last',metadata:{host:'last.example'},chains:['ISP']}
assert.equal(bounded.sample({connections:[row]}),true)
assert.equal(bounded.sample({connections:[row]}),false)
assert.equal(bounded.sample({connections:[{...row,download:23}]}),true)
assert.equal(bounded.sample({connections:[{...row,download:23,chains:['VPN']}]}),true)
for(let i=0;i<10003;i++) bounded.sample({connections:[{id:i,metadata:{host:i+'.example'}}]})
assert.equal(bounded.domains.size,10000)
assert(!bounded.domains.has('last.example') && bounded.domains.has('10002.example'))
assert.equal(bounded.report().evicted,4)
console.log('PASS: traffic stats aggregation, unmatched rules, domain filtering and no auto rule changes')
