'use strict'
// Publish a verified local build as a draft first. Never copy the workspace or use user configuration.
const fs = require('node:fs')
const path = require('node:path')
const https = require('node:https')
const { execFileSync } = require('node:child_process')
const { verify,hash } = require('../Windows/tools/updates.cjs')
const repo = 'WeiXunWuMing/mihomo-tray'
const api = '/repos/'+repo+'/releases'
const out = path.resolve(process.argv[2])
const git = (...args) => execFileSync('git',args,{cwd:path.resolve(__dirname,'..'),encoding:'utf8',windowsHide:true}).trim()
const read = name => fs.readFileSync(path.join(out,name))
const assert = require('node:assert/strict')
const manifest = verify(read('manifest.json'))
const tag = manifest.tag
assert(/^v\d+\.\d+\.\d+$/.test(tag))
const head = git('rev-parse','HEAD')
const kit = 'Mihomo-Standalone-'+tag.slice(1)+'-Windows-x64'
const token = execFileSync('git',['credential','fill'],{
  input:'protocol=https\nhost=github.com\n\n',encoding:'utf8',windowsHide:true,
  env:{...process.env,GIT_TERMINAL_PROMPT:'0'},stdio:['pipe','pipe','ignore']
}).match(/^password=(.+)$/m)?.[1]
assert(token,'GitHub credential unavailable')
const agent = new https.Agent({proxyEnv:process.env})
function request(method,route,body,name) {
  const data = name ? body : body && Buffer.from(JSON.stringify(body))
  const headers = {Authorization:'Bearer '+token,'User-Agent':'Mihomo-Standalone-Release',Accept:'application/vnd.github+json'}
  if(data) {
    headers['Content-Type']=name?'application/octet-stream':'application/json'
    headers['Content-Length']=data.length
  }
  return new Promise((resolve,reject)=>{
    const req=https.request({hostname:name?'uploads.github.com':'api.github.com',method,path:route,headers,agent,
      signal:AbortSignal.timeout(name?3600000:60000)},res=>{
      const data=[]
      res.on('error',reject)
      res.on('data',b=>data.push(b))
      res.on('end',()=>{
        if(res.statusCode<200||res.statusCode>=300) return reject(Error('GitHub '+method+' '+res.statusCode))
        try { resolve(JSON.parse(Buffer.concat(data))) } catch { reject(Error('GitHub response error')) }
      })
    })
    req.on('error',reject)
    req.setTimeout(120000,()=>req.destroy(Error('GitHub connection stalled. Re-run publish.cjs to resume the draft.')))
    if (!name) return req.end(data)
    let sent=0
    function writeNext() {
      if(req.destroyed) return
      if(sent>=data.length) return req.end()
      const block=data.subarray(sent,sent+256*1024)
      if(sent%(4*1024*1024)===0) console.log(name+' '+Math.floor(100*sent/data.length)+'%')
      sent+=block.length
      req.write(block,writeNext)
    }
    writeNext()
  })
}
async function ensureLegacyUpgrade(releases) {
  if (manifest.release!==20) return
  const alias='R20'
  let bridge=releases.find(r=>r.tag_name===alias)
  if(!bridge) bridge=await request('POST',api,{tag_name:alias,target_commitish:head,draft:true,prerelease:true,
    name:'旧版控制中心自动升级入口（无需手动下载）',
    body:'仅供旧版面板自动获取控制中心。新安装请使用[最新正式版](https://github.com/'+repo+'/releases/latest)。'})
  assert(bridge.prerelease && bridge.target_commitish===head)
  const asset=bridge.assets.find(a=>a.name==='app.gz') ||
    await request('POST',api+'/'+bridge.id+'/assets?name=app.gz',read('app.gz'),'app.gz')
  assert.equal(asset.state,'uploaded')
  assert.equal(asset.digest,'sha256:'+manifest.legacyItems.app.sha)
  if(bridge.draft) await request('PATCH',api+'/'+bridge.id,{draft:false,prerelease:true,make_latest:'false'})
  console.log('Verified legacy upgrade asset')
}
async function publish(){
  assert.equal(path.basename(out),tag)
  assert.equal(git('status','--porcelain'),'','Commit all source changes before publishing')
  assert.equal(git('ls-remote','origin','refs/heads/main').split(/\s/)[0],head,'Push main first')
  const files = ['manifest.json',kit+'.zip']
  for(const [kind,item] of Object.entries(manifest.items)) {
    if(item.rev!==manifest.release) continue
    const name = kind+'.gz'
    assert.equal(hash(read(name)),item.sha)
    files.push(name)
  }
  const sums=read('SHA256SUMS.txt').toString().trim().split(/\r?\n/).sort()
  assert.deepEqual(sums,files.map(n=>hash(read(n))+'  '+n).sort())
  files.push('SHA256SUMS.txt')
  const releases = await request('GET',api+'?per_page=100')
  let release = releases.find(r=>r.tag_name===tag)
  const body = manifest.notes+'\n\n[下载完整包]('+ 'https://github.com/'+repo+'/releases/download/'+tag+'/'+kit+'.zip)'+
    '\n\n新用户解压完整包，双击 MihomoLauncher.exe。已有控制中心的用户可在设置中检查更新。'+
    '请保留个人配置。安装期间代理可能短暂中断。其余组件供面板自动下载，无需手动解压。'
  if(!release) release = await request('POST',api,{tag_name:tag,target_commitish:head,name:'Mihomo Standalone '+tag.slice(1),body,draft:true})
  assert(release.draft && release.target_commitish===head,'Tag already published or draft has a different commit')
  for (const name of files) {
    const bytes=read(name)
    const existing=release.assets.find(a=>a.name===name)
    const result=existing||await request('POST',api+'/'+release.id+'/assets?name='+encodeURIComponent(name),bytes,name)
    assert.equal(result.state,'uploaded')
    assert.equal(result.size,bytes.length)
    assert.equal(result.digest,'sha256:'+hash(bytes))
    console.log('Verified '+name)
  }
  const draft=await request('GET',api+'/'+release.id)
  assert.deepEqual(draft.assets.map(a=>a.name).sort(),files.sort())
  await ensureLegacyUpgrade(releases)
  const published=await request('PATCH',api+'/'+release.id,{draft:false,make_latest:'true'})
  console.log(published.html_url)
}
publish().catch(e=>{console.error(e.message);process.exitCode=1}).finally(()=>agent.destroy())
