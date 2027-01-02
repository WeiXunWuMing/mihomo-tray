'use strict'
// Run by release.ps1 in a freshly extracted, pinned distribution.
const fs = require('node:fs')
const path = require('node:path')
const crypto = require('node:crypto')
const { gzipSync } = require('node:zlib')
const assert = require('node:assert/strict')
const repo = path.resolve(__dirname,'..')
const src = path.join(repo,'Windows')
const { allowed, appFiles, hash, verify, ruleSequence, bypassSequence, verifyRules, unpack } = require(path.join(src,'tools/updates.cjs'))
const routes = require(path.join(src,'tools/routes.cjs'))
const [stage, output, prev, notesFile] = process.argv.slice(2)
function sign(payload,rev) {
  const key=crypto.createPrivateKey({key:Buffer.from(fs.readFileSync(0,'utf8').trim(),'base64'),type:'pkcs8',format:'der'})
  const signature=crypto.sign(null,Buffer.from(payload),key).toString('base64')
  if (!rev) return JSON.stringify({payload,signature})
  // Keep the v1 signature for R19 clients.
  const sequenceSignature=crypto.sign(null,ruleSequence(rev,payload),key).toString('base64')
  const bypassSignature=crypto.sign(null,bypassSequence(rev,payload,proxyBypass),key).toString('base64')
  return JSON.stringify({payload,signature,rev,sequenceSignature,proxyBypass,bypassSignature})
}
const ruleManifest=path.join(src,'rules/manifest.json')
const bypassBytes=fs.readFileSync(path.join(src,'rules',routes.bypassFile))
const proxyBypass=routes.proxyBypass(JSON.parse(bypassBytes))
const rules={}
for(const name of routes.ruleFiles) {
  const source=path.join(src,'rules',name)
  if (!fs.existsSync(source) && ['residential.yaml','ai.yaml'].includes(name)) rules[name]=null
  else {
    assert(fs.lstatSync(source).isFile(),name)
    rules[name]=Buffer.from(fs.readFileSync(source,'utf8').replaceAll('\r\n','\n'))
    assert(rules[name].length && rules[name].length<=4*1024*1024,name)
  }
}
if (stage==='--sign-rules') {
  const previous=fs.readFileSync(ruleManifest)
  const rev=verifyRules(previous).rev+1
  const signed=sign(routes.manifest(rules),rev)
  verifyRules(signed,rules)
  fs.writeFileSync(ruleManifest,signed+'\n')
  return
}
assert.deepEqual(verifyRules(fs.readFileSync(ruleManifest),rules).proxyBypass,proxyBypass)
const last = prev === '-' ? null : verify(fs.readFileSync(prev))
const release = (last?.release ?? 9)+1
const tag=path.basename(output)
assert(/^v\d+\.\d+\.\d+$/.test(tag))
const version=tag.slice(1)
const file = name => path.join(stage,name)
const read = name => fs.readFileSync(file(name))
const write = (name,b) => fs.writeFileSync(file(name),b)
const dist = 'zashboard/dist/'
const index = dist+'index.html'
const ext = dist+'mihomo-control.js'
const assets = fs.readdirSync(file(dist),{recursive:true,withFileTypes:true})
  .filter(d=>d.isFile()).map(d=>path.relative(stage,path.join(d.parentPath,d.name)).replaceAll('\\','/'))
  .filter(n=>n!==ext).sort()
const groups = {app:appFiles, launcher:['MihomoLauncher.exe'], mihomo:['mihomo.exe'], zashboard:assets}
const patch = [...appFiles, 'tools/update.pub', 'tools/versions.json','tools/core-receipt.json', ext, index]
for(const name of routes.downloads) write('rules/'+name,rules[name])
write('rules/'+routes.bypassFile,bypassBytes)
for (const name of [...appFiles, 'tools/update.pub', 'MihomoLauncher.exe']) {
  const source = path.join(src,name)
  assert(fs.lstatSync(source).isFile(),name)
  fs.copyFileSync(source,file(name))
}
// Initial imports and online updates use the same rules.
write('tools/template.yaml',routes.mergeRoutes(read('tools/template.yaml').toString(), {
  'direct.yaml':rules['direct.yaml']
}).content)
for (const name of ['rules/.revision','tools/使用说明.txt','tools/check.cjs','tools/port-check.cjs','tools/stats-check.cjs','tools/control-check.cjs']) {
  if (fs.existsSync(file(name))) fs.unlinkSync(file(name))
}
const html = read(index).toString().replace(/<script\s+src="\.\/mihomo-control\.js(?:\?[^" ]*)?"\s*><\/script>/g,'')
assert(html.includes('</body>'))
write(index,html)
const versions = {app:version, launcher:version, mihomo:'v1.19.33', zashboard:'v3.30.0'}
const items = {}, changed = []
for (const [kind, names] of Object.entries(groups)) {
  const data = {}
  for (const name of names) {
    assert(allowed(kind,name),name)
    data[name]=read(name).toString('base64')
  }
  const bytes=gzipSync(JSON.stringify(data),{level:6})
  const item={rev:release,tag,version:versions[kind],size:bytes.length,sha:hash(bytes)}
  if (kind==='mihomo') item.coreHash=hash(read('mihomo.exe'))
  const test = unpack(kind,bytes,item)
  for (const name of names) assert.deepEqual(test.get(name),read(name))
  if (last?.items[kind].sha === item.sha) items[kind]=last.items[kind]
  else {
    items[kind]=item
    changed.push(kind)
    fs.writeFileSync(path.join(output,kind+'.gz'),bytes,{flag:'wx'})
  }
}
assert(changed.length,'No software changes. Publish rule changes separately.')
const notes = notesFile ? fs.readFileSync(notesFile,'utf8').trim() :
  '更新组件 · '+changed.map(k=>({app:'控制中心',launcher:'启动器',mihomo:'Mihomo',zashboard:'Zashboard'}[k])).join('、')
assert(notes && notes.length<=2500 && !/(?:[a-z]:[\\/]|[?&]token=|https?:\/\/|@|password|secret\s*:|gh[pousr]_)/i.test(notes))
// R10–R19 construct "download/R<rev>" themselves. Keep their first upgrade fixed.
const legacy=release===20 ? items : last.legacyItems
assert.equal(legacy.app.rev,20)
const payload=JSON.stringify({format:1,release,tag,notes,items:legacy,components:items})
const signed = sign(payload)
assert.equal(verify(signed).release,release)
fs.writeFileSync(path.join(output,'manifest.json'),signed,{flag:'wx'})
write('tools/versions.json',JSON.stringify(items,null,2))
write('tools/core-receipt.json',signed)
const js=read('tools/panel-extension.js')
write(ext,js)
write(index,html.replace('</body>','<script src="./mihomo-control.js?v='+hash(js).slice(0,12).toUpperCase()+'"></script></body>'))
for (const name of fs.readdirSync(stage,{recursive:true,withFileTypes:true}).filter(f=>f.isFile())) {
  const relative = path.relative(stage,path.join(name.parentPath,name.name)).replaceAll('\\','/')
  assert(!/(^|\/)(private|reports|\.git|cache\.db|config\.yaml)(\/|$)|\.(token|log|key|dpapi|tmp|bak)$/i.test(relative))
  assert(patch.includes(relative) || Object.values(groups).flat().includes(relative) ||
    /^(?:licenses\/|rules\/|tools\/node_modules\/yaml\/|tools\/node\.exe$|geoip\.metadb$|geosite\.dat$)/.test(relative),relative)
}
fs.writeFileSync(path.join(path.dirname(stage),'patch.txt'),patch.join('\n'))
console.log(tag+' verified components: '+changed.join(', '))
