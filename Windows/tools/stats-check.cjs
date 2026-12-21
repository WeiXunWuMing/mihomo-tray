'use strict'

const assert = require('node:assert/strict')
const { TrafficLedger, normalizeHost, isUnmatched } = require('./stats.cjs')

assert.equal(normalizeHost('ChatGPT.COM.'), 'chatgpt.com')
assert.equal(normalizeHost('https://chatgpt.com/path'), null)
assert.equal(normalizeHost('192.0.2.1'), null)
assert.equal(isUnmatched({ rule: 'MATCH' }), true)
assert.equal(isUnmatched({ rule: 'DOMAIN-SUFFIX', rulePayload: 'openai.com' }), false)

const ledger = new TrafficLedger()
ledger.sample({ connections: [
  { id: 'a', metadata: { host: 'chatgpt.com' }, chains: ['VPN 节点', 'ISP'], download: 100, upload: 20, rule: 'MATCH' },
  { id: 'b', metadata: { host: 'api.openai.com' }, download: 10, upload: 3, rule: 'DOMAIN-SUFFIX', rulePayload: 'openai.com' },
  { id: 'ip', metadata: { host: '192.0.2.1' }, download: 999, upload: 999, rule: 'MATCH' }
] })
ledger.sample({ connections: [
  { id: 'a', metadata: { host: 'chatgpt.com' }, download: 150, upload: 25, rule: 'MATCH' },
  { id: 'b', metadata: { host: 'api.openai.com' }, download: 30, upload: 8, rule: 'DOMAIN-SUFFIX', rulePayload: 'openai.com' }
] })
const report = ledger.report()
const chatgpt = report.domains.find(domain => domain.host === 'chatgpt.com')
const api = report.domains.find(domain => domain.host === 'api.openai.com')
assert.deepEqual([chatgpt.download, chatgpt.upload, chatgpt.unmatchedConnections], [50, 5, 1])
assert.deepEqual([api.download, api.upload, api.unmatchedConnections], [20, 5, 0])
assert.deepEqual(report.unmatched.map(domain => domain.host), ['chatgpt.com'])
assert.equal(report.domains.some(domain => domain.host === '192.0.2.1'), false)
assert.equal(chatgpt.routes.some(route => route.route === 'VPN 节点 -> ISP'), true)
console.log('PASS: traffic stats aggregation, unmatched rules, domain filtering and no auto rule changes')
