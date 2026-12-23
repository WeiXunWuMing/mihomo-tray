'use strict'
const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const crypto = require('node:crypto')
const { gzipSync } = require('node:zlib')
const u = require('./updates.cjs')
const yaml = require('yaml')
const {publicKey,privateKey} = crypto.generateKeyPairSync('ed25519')
const dir = fs.mkdtempSync(path.join(require('node:os').tmpdir(),'mihomo-check-'))
const file = n => path.join(dir,n)
const current = u.status().local
const version = Math.max(...Object.values(current).map(x=>x.rev))+1
const payload=JSON.stringify({format:1,release:version,notes:'test',items:{...current,app:{...current.app,rev:version,sha:'b'.repeat(64)}}})
const envelope={payload,signature:crypto.sign(null,Buffer.from(payload),privateKey).toString('base64')}
const data=u.verify(JSON.stringify(envelope),publicKey)
assert.throws(()=>u.verify(JSON.stringify(envelope)))
assert.throws(()=>u.verify(JSON.stringify({...envelope,payload:payload+' '}),publicKey))
assert.deepEqual(u.changes(data,current,'software'),['app'])
assert.deepEqual(u.changes(data,current,'core'),[])
assert.deepEqual(u.changes({items:current},data.items,'software'),[])
const legacy=JSON.parse(payload)
const signedComponents=tag=>{
  const components={...legacy.items,app:{...legacy.items.app,tag}}
  const payload=JSON.stringify({...legacy,items:current,components})
  return u.verify(JSON.stringify({payload,signature:crypto.sign(null,Buffer.from(payload),privateKey).toString('base64')}),publicKey)
}
assert.equal(signedComponents('v0.1.1').items.app.tag,'v0.1.1')
assert.deepEqual(signedComponents('v0.1.1').legacyItems,current)
assert.throws(()=>signedComponents('../latest'))
for(const name of ['private/config.yaml','../outside','zashboard/dist/../file.js','tools/versions.json','zashboard/dist/mihomo-control.js','zashboard/dist/dir\\file.js']) {
  const bytes=gzipSync(JSON.stringify({[name]:'eA=='}))
  assert.throws(()=>u.unpack('zashboard',bytes,{sha:u.hash(bytes),size:bytes.length}))
}
const bytes=gzipSync(JSON.stringify({'MihomoLauncher.exe':'eA=='}))
const item={sha:u.hash(bytes),size:bytes.length}
assert.equal(u.unpack('launcher',bytes,item).get('MihomoLauncher.exe').toString(),'x')
bytes[0]^=1
assert.throws(()=>u.unpack('launcher',bytes,item))
const template=fs.readFileSync(path.join(__dirname,'template.yaml'),'utf8')
const previous='# keep\nmixed-port: 8999\nallow-lan: true\ntun: {enable: true}\nrules: [MATCH]\n'
const next=u.migrate(previous,template)
const {sniffer,...retained}=yaml.parse(next)
assert.deepEqual(retained,yaml.parse(previous))
assert.ok(sniffer.enable && next.includes('# keep'))
const off=previous+'sniffer: {enable: false}\n'
assert.equal(u.migrate(off,template),off)
assert.equal(u.migrate(next,template),next)
async function test() {
  fs.mkdirSync(file('private'))
  fs.writeFileSync(file('private/config.yaml'),previous)
  fs.writeFileSync(file('cache.db'),'unchanged')
  fs.writeFileSync(file('app'),'old')
  const patch=new Map([['app',Buffer.from('new')],['added',Buffer.from('data')]])
  for(const fail of ['validation','startup']) {
    await assert.rejects(u.install(patch,async()=>{throw Error('startup')},dir,()=>{
      if(fail==='validation') throw Error('validation')
    }),/回滚/)
    assert.equal(fs.readFileSync(file('app'),'utf8'),'old')
    assert.ok(!fs.existsSync(file('added')))
  }
  await u.install(patch,async()=>{},dir,()=>{})
  assert.equal(fs.readFileSync(file('app'),'utf8'),'new')
  assert.equal(fs.readFileSync(file('private/config.yaml'),'utf8'),previous)
  assert.equal(fs.readFileSync(file('cache.db'),'utf8'),'unchanged')
  console.log('PASS: signatures, integrity, allowlist, version gates, configuration and rollback')
}
test().finally(()=>fs.rmSync(dir,{recursive:true,force:true}))
