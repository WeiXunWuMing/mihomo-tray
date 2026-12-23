// Only the subscription's outbound nodes are accepted. No provider-supplied routes, listeners or scripts.
const fs = require('node:fs'), path = require('node:path'), net = require('node:net'), https = require('node:https'), crypto = require('node:crypto')
const {spawnSync} = require('node:child_process')
const yaml = require('yaml')
const root = path.dirname(__dirname), file = path.join(root, 'private','config.yaml')
const template = path.join(__dirname,'template.yaml')
const limit = 4 * 1024 * 1024
const wmsMapLimit = 256 * 1024
const wmsMapUrls = ['https://wmxos.oss-cn-shenzhen.aliyuncs.com/wm1/wm1xiaoyuan200.json']
const wmsMapKey = Buffer.from('crOzBs5DROpB#ryNtvIQDav#qmPWaLt9')
const wmsMapIv = Buffer.from('!9I#x!x1YoMPEATE')
const check = (ok,msg) => { if (!ok) throw Object.assign(new Error(msg),{safe:true}) }
const readYaml = text => yaml.parse(text,{maxAliasCount:50,logLevel:'error'})
const fields = new Set(('name type server port password uuid alterId cipher udp tls sni servername client-fingerprint fingerprint skip-cert-verify alpn network ws-opts grpc-opts reality-opts flow packet-encoding udp-over-tcp udp-over-tcp-version packet-addr ip-version').split(' '))
function validateEndpoint(p) {
  check(typeof p.server==='string' && p.server.length<=253 &&
    (net.isIPv4(p.server)||/^(?!-)[a-z0-9.-]+\.[a-z]{2,}$/i.test(p.server)) &&
    !/^(?:0\.|10\.|127\.|169\.254\.|172\.(?:1[6-9]|2\d|3[01])\.|192\.168\.|localhost\b)|\.(?:localhost|local|invalid)$/i.test(p.server) &&
    Number.isInteger(p.port) && p.port>0 && p.port<=65535,'线路地址或端口无效')
}
function fetchWmsMapBytes(address) {
  const u = new URL(address)
  check(u.protocol === 'https:', 'WMSXWD 映射地址必须使用 HTTPS')
  return new Promise((resolve,reject) => {
    const req = https.get(u, { agent:false, rejectUnauthorized:true, signal:AbortSignal.timeout(12000), headers:{Accept:'*/*'} }, res => {
      if (res.statusCode !== 200) { res.resume(); reject(new Error('WMS 映射服务器返回 HTTP '+res.statusCode)); return }
      const chunks=[]; let length=0
      res.on('data', b => { length += b.length; if (length > wmsMapLimit) { res.destroy(new Error('size')); return } chunks.push(b) })
      res.on('error', reject)
      res.on('end', () => resolve(Buffer.concat(chunks)))
    })
    req.on('error', reject)
  })
}
function decodeWmsMap(raw) {
  const text = raw.toString('utf8').trim()
  let plain = text
  if (!/^[\[{]/.test(text)) {
    const decipher = crypto.createDecipheriv('aes-256-cbc', wmsMapKey, wmsMapIv)
    plain = Buffer.concat([decipher.update(Buffer.from(text, 'base64')), decipher.final()]).toString('utf8')
  }
  const value = JSON.parse(plain)
  const rows = Array.isArray(value) ? value : value?.campusNetwork || value?.hosts || []
  const hosts = Object.create(null)
  for (const row of rows) {
    const domain = typeof row?.domain === 'string' ? row.domain.trim().toLowerCase() : ''
    const ip = net.isIPv4(row?.ip) ? row.ip : (Array.isArray(row?.targets) && net.isIPv4(row.targets[0]) ? row.targets[0] : '')
    if (/^(?!-)[a-z0-9.-]+\.[a-z]{2,}$/i.test(domain) && ip) hosts[domain] = ip
  }
  check(Object.keys(hosts).length > 0, 'WMSXWD 映射文件为空')
  return hosts
}
async function loadWmsMap() {
  let last = '未找到映射文件'
  for (const address of wmsMapUrls) {
    try { return {hosts:decodeWmsMap(await fetchWmsMapBytes(address)), source:'WMSXWD OSS'} }
    catch (e) { last = e.message }
  }
  return {hosts:Object.create(null), source:`未获取（${last}）`}
}
function importNodes(text,c,wms=false,externalHosts={}) {
  const data = readYaml(text), source=data?.proxies
  const hosts=Object.create(null)
  const mapped = {...externalHosts, ...(data.hosts || {})}
  check(Array.isArray(source) && source.length>0 && source.length<=500,'订阅不含有效节点')
  const ids = new Set(['DIRECT','REJECT','GLOBAL','PASS','COMPATIBLE','ISP','住宅',...c['proxy-groups'].map(g=>g.name)])
  const nodes = source.map(p=>{
    validateEndpoint(p)
    check(['anytls','ss','trojan','vless','vmess','hysteria2'].includes(p.type) && typeof p.name==='string' &&
      p.name.length>0 && p.name.length<128 && !/[\p{C},]/u.test(p.name) && !ids.has(p.name),'不支持的节点类型或重名')
    ids.add(p.name)
    check(Object.keys(p).every(k=>fields.has(k)) && (!p.network || ['ws','tcp','grpc'].includes(p.network)),'节点含未审核的字段，已停止导入')
    return p
  }).filter(p=>{
    if(!wms || !p.name.includes('客户端') || net.isIPv4(p.server)) return true
    // WMSXWD 专用域名需要本人订阅内明确提供对应映射，避免交给公共 DNS。
    const ip=mapped[p.server] || mapped[p.server.toLowerCase()]
    if(!net.isIPv4(ip)) return false
    validateEndpoint({server:ip,port:p.port})
    hosts[p.server]=ip
    return true
  })
  check(nodes.length>0,'没有可用的节点，原配置已保留')
  const local={...c.hosts}
  for (const p of nodesOf(c)) {
    if (p.name.includes('客户端') && !net.isIP(p.server) && net.isIPv4(local[p.server])) delete local[p.server]
  }
  c.hosts={...local,...hosts}
  const clientNodes=nodes.filter(p=>p.name.includes('客户端'))
  const preferred=(wms && clientNodes.find(p=>p.type==='anytls' && /美国\s*05(?!\d)/.test(p.name))) || clientNodes[0] || nodes[0]
  const names=[preferred,...nodes.filter(p=>p!==preferred)].map(p=>p.name)
  const [vpn,pre,ai,download]=c['proxy-groups']
  const clientGroup=c['proxy-groups'].find(g=>g.name==='🔒 WMSXWD 客户端')
  // Only migrate the exact old bootstrap layout. Leave individually edited selectors alone.
  if (ai.proxies.length===2 && ai.proxies[0]===vpn.name && ai.proxies[1]==='DIRECT') {
    const defaults=readYaml(fs.readFileSync(template,'utf8'))['proxy-groups']
    const groups=c['proxy-groups']
    const matches=defaults.filter((_,i)=>i===2 || i>=5)
    if (matches.every(g=>groups.some(item=>item.name===g.name &&
      JSON.stringify(item.proxies)===JSON.stringify([...g.proxies,'DIRECT'])))) {
      for (const g of matches) groups.find(item=>item.name===g.name).proxies.pop()
    }
  }
  // Older kits hid every selector, including the only group in Zashboard's Nodes tab.
  if ([vpn,pre,ai,download,clientGroup].every(g=>g?.hidden===true)) {
    for (const group of [vpn,pre,ai]) delete group.hidden
  }
  if(clientGroup) {
    // A hidden selector must still be nonempty. Without clients, vpn never links back.
    clientGroup.proxies=clientNodes.length ? clientNodes.map(p=>p.name) : [vpn.name]
    clientGroup.hidden=clientNodes.length===0
  }
  vpn.proxies=[...(clientGroup && clientNodes.length ? [clientGroup.name] : []),...names]
  pre.proxies=[vpn.name,...(clientGroup && clientNodes.length ? [clientGroup.name] : []),...names]
  download.proxies=[vpn.name,...(clientGroup && clientNodes.length ? [clientGroup.name] : []),...names]
  c.proxies=[...c.proxies.filter(p=>p['dialer-proxy']),...nodes]
  return {source:source.length,nodes:nodes.length,client:clientNodes.length,preferred:preferred.name,skipped:source.length-nodes.length,mapped:Object.keys(hosts).length,unverified:nodes.filter(p=>p['skip-cert-verify']&&!p.fingerprint).length}
}
function decodeCredential(value) {
  try { return decodeURIComponent(String(value || '')) } catch { throw new Error('代理配置中的用户名或密码编码无效') }
}
function parseEgress(value) {
  if (!value || typeof value !== 'object') throw new Error('代理配置为空')
  if (value.type === 'remove') {
    check(['ISP','住宅'].includes(value.name),'无效的代理名称')
    return {name:value.name, type:'remove'}
  }
  let p = value
  const raw = typeof value.raw === 'string' ? value.raw.trim() : ''
  if (raw) {
    if (/^(?:https?|socks5h?):\/\//i.test(raw)) {
      let u
      try { u = new URL(raw) } catch { throw new Error('代理地址格式无效') }
      check(u.protocol!=='https:','暂不支持 HTTPS 代理，请使用服务商提供的 HTTP 或 SOCKS5 地址')
      p = { type:u.protocol.slice(0,-1), server:u.hostname, port:Number(u.port || (u.protocol==='http:' ? 80 : 0)), username:decodeCredential(u.username), password:decodeCredential(u.password) }
    } else {
      try { p = JSON.parse(raw) } catch {
        try { p = readYaml(raw) } catch { throw new Error('无法识别代理配置，请粘贴 YAML、JSON 或代理 URI') }
      }
      if (Array.isArray(p?.proxies)) p = p.proxies.find(item => ['http','socks5','socks5h'].includes(String(item?.type || '').toLowerCase()))
      else if (p?.proxy && typeof p.proxy === 'object') p = p.proxy
      if (!p) throw new Error('配置中没有 HTTP 或 SOCKS5 代理')
    }
  }
  const type = String(p.type || value.type || '').toLowerCase().replace('socks5h','socks5')
  check(type!=='https' && !(type==='http' && p.tls && p.tls!=='false'),'暂不支持 HTTPS 代理，请使用服务商提供的 HTTP 或 SOCKS5 地址')
  const parsed = {
    name: value.name || p.name,
    type,
    server: String(p.server || p.host || p.address || '').trim(),
    port: Number(p.port),
    username: String(p.username ?? p.user ?? '').replace(/[\r\n\0]/g,''),
    password: String(p.password ?? p.pass ?? '').replace(/[\r\n\0]/g,'')
  }
  check(['ISP','住宅'].includes(parsed.name),'仅支持 ISP 和住宅')
  check(['http','socks5'].includes(parsed.type),'代理类型仅支持 HTTP 或 SOCKS5')
  validateEndpoint(parsed)
  return parsed
}
function setExit(c,value) {
  const p=parseEgress(value)
  if (value.keepCredentials && p.type!=='remove' && !value.raw) {
    const saved=c.proxies.find(x=>x.name===p.name)
    check(saved && saved.server===p.server && Number(saved.port)===p.port,'代理地址或端口已变更，请重新填写凭据')
    p.username ||= saved.username || ''
    p.password ||= saved.password || ''
  }
  const [vpn,pre,ai]=c['proxy-groups']
  const existed=c.proxies.some(x=>x.name===p.name)
  c.proxies=c.proxies.filter(x=>x.name!==p.name)
  if(p.type!=='remove'){
    c.proxies.unshift({name:p.name,type:p.type,server:p.server,port:p.port,username:p.username,password:p.password,udp:false,'dialer-proxy':pre.name})
  }
  const out=c.proxies.filter(x=>x['dialer-proxy'] && !x.server.endsWith('.invalid')).map(x=>x.name)
  require('./routes.cjs').syncExit(c,p.name,out.includes(p.name))
  for(const g of c['proxy-groups']) {
    if(!Array.isArray(g.proxies)) continue
    if(p.type==='remove') {
      if(!g.proxies.includes(p.name)) continue
      g.proxies=g.proxies.filter(n=>n!==p.name)
      if(!g.proxies.length && g===ai) g.proxies.push(vpn.name)
      check(g.proxies.length || g.use?.length,'请先给仅使用此出口的分组添加其他选项')
    } else if(!existed && !g.proxies.includes(p.name)) {
      if(g===ai) {
        const standard=g.proxies.at(-1)===vpn.name && g.proxies.slice(0,-1).every(n=>out.includes(n))
        g.proxies.splice(standard ? g.proxies.length-1 : g.proxies.length,0,p.name)
      } else if(g.proxies.includes(ai.name)) g.proxies.push(p.name)
    }
  }
}
function save(c) {
  const next=yaml.stringify(c,{lineWidth:0,aliasDuplicateObjects:false})
  const result=spawnSync(path.join(root,'mihomo.exe'),['-t','-d',root,'-f','-'],{input:next,windowsHide:true,timeout:15000})
  check(result.status===0,'内核校验未通过，原配置已保留')
  const temp=path.join(root,'private','config-'+require('node:crypto').randomUUID()+'.tmp')
  try {fs.writeFileSync(temp,next,{flag:'wx'}); fs.renameSync(temp,file)}
  finally {if(fs.existsSync(temp))fs.unlinkSync(temp)}
}
function repairSecret(c) {
  if (typeof c.secret === 'string' && /^[a-f0-9]{64}$/i.test(c.secret)) return false
  c.secret=crypto.randomBytes(32).toString('hex')
  return true
}
const apiBase='https://ali.xiajunhuagong.cn/api/v1'
const wmsHeaders={'User-Agent':'wmsxwd123',wmsxwd1:'2.0.0',Accept:'application/json'}

function requestText(u,headers,body) {
  return new Promise((resolve,reject)=>{
    const client=u.protocol==='https:' ? https : require('node:http')
    const req=client.request(u,{agent:false,rejectUnauthorized:true,signal:AbortSignal.timeout(18000),
      method:body?'POST':'GET',headers},res=>{
      if(res.statusCode!==200){
        res.destroy()
        reject(Object.assign(new Error('服务商返回 HTTP '+res.statusCode),{safe:true,status:res.statusCode}))
        return
      }
      const chunks=[]
      let length=0
      res.on('data',b=>{length+=b.length;if(length>limit)res.destroy(new Error('size'));else chunks.push(b)})
      res.on('error',reject)
      res.on('end',()=>resolve({text:Buffer.concat(chunks).toString('utf8'),hours:Number(res.headers['profile-update-interval'])}))
    })
    req.on('error',reject)
    req.end(body)
  })
}

async function download(address,wms,allowHttp=false,auto=false) {
  const u=new URL(address)
  if (auto) validateEndpoint({server:u.hostname,port:Number(u.port||443)})
  check(!u.username&&!u.password&&!u.hash&&(u.protocol==='https:'||(u.protocol==='http:'&&allowHttp)),'请使用 HTTPS，HTTP 需另行授权')
  // Both import paths must request the same WMSXWD node list.
  const headers=wms ? {...wmsHeaders,'User-Agent':wmsHeaders['User-Agent']+' clash.meta/1.0',Accept:'*/*'} :
    {'User-Agent':'clash.meta/1.19.33',Accept:'*/*'}
  return requestText(u,headers)
}

async function fetchSubscription(source) {
  if(source.kind==='normal') return download(source.url,false,false,true)
  check(source.kind==='wms','订阅类型无效')
  async function login() {
    check(source.email && source.password,'登录已过期，请重新设置自动更新')
    const body=JSON.stringify({email:source.email,password:source.password})
    const res=await requestText(new URL(apiBase+'/passport/auth/login'),{...wmsHeaders,'Content-Type':'application/json'},body)
    const auth=JSON.parse(res.text)?.data?.auth_data
    check(typeof auth==='string' && auth.length>0 && auth.length<=16384 && !/[\r\n]/.test(auth),'登录失败，请核对邮箱和密码')
    source.auth=auth
  }
  const metadata=()=>requestText(new URL(apiBase+'/user/getSubscribe'),{...wmsHeaders,Authorization:source.auth})
  const cached=!!source.auth
  if(!cached) await login()
  let response
  try { response=await metadata() }
  catch(e) {
    if(!cached || ![401,403,404,410].includes(e.status)) throw e
    await login()
    response=await metadata()
  }
  const address=JSON.parse(response.text)?.data?.subscribe_url
  check(typeof address==='string' && /^https?:\/\//i.test(address),'未获取到订阅地址，请检查套餐或重新设置')
  // Never send the panel session to the download server or retry a one-use URL.
  return download(address,true,source.allowHttp===true,true)
}

const nodesOf=c=>(c?.proxies || []).filter(p=>!p['dialer-proxy'])
const nodeId=c=>crypto.createHash('sha256').update(JSON.stringify(nodesOf(c))).digest('hex')
function refreshPlan(current,text,wms,mapping) {
  const doc=yaml.parseDocument(current,{logLevel:'error'})
  check(!doc.errors.length,'本地配置无法解析')
  const config=doc.toJS({maxAliasCount:50})
  const groups=config['proxy-groups']
  check(['🚀 节点选择','🔗 AI 前置','🤖 AI 链路','📥 下载节点'].every((n,i)=>groups?.[i]?.name===n),
    '节点分组已自定义，请手动导入')
  const before=nodesOf(config), hosts={...config.hosts}, priorId=nodeId(config)
  const hidden=groups.map(g=>g.hidden)
  const lengths=groups.map(g=>g.proxies?.length)
  const info=importNodes(text,config,wms,mapping)
  check(!info.skipped,'有 '+info.skipped+' 个客户端节点缺少地址映射，已保留原配置，请稍后重试')
  if(wms && !info.client) {
    const prior=before.filter(p=>p.name.includes('客户端')).length
    check(!prior,'收到 '+info.source+' 个节点，识别到 0 个客户端专用节点。已保留原来的 '+prior+' 个专用节点，请核对账号和套餐后重试')
  }
  const previous=new Map(before.map(p=>[p.name,p]))
  const after=nodesOf(config)
  let added=0,updated=0
  for(const p of after) {
    const old=previous.get(p.name)
    if(!old) added++
    else if(!require('node:util').isDeepStrictEqual(old,p) ||
      !require('node:util').isDeepStrictEqual(config.hosts[p.server],hosts[p.server])) updated++
    previous.delete(p.name)
  }
  const removed=previous.size
  const changed=added || updated || removed
  const migrated=i=>(i===2 || i>=5) && lengths[i]!==groups[i].proxies?.length
  if(!changed && groups.every((g,i)=>g.hidden===hidden[i] && !migrated(i))) return {info,id:priorId,note:'节点无变化'}
  if(changed) {
    // Keep unrelated hosts, ISP, routing rules, and comments outside managed lists.
    doc.set('hosts',doc.createNode(config.hosts))
    doc.set('proxies',doc.createNode(config.proxies))
  }
  for(const [i,g] of groups.entries()) {
    if(migrated(i) || (changed && ([0,1,3].includes(i) || g.name==='🔒 WMSXWD 客户端')))
      doc.setIn(['proxy-groups',i,'proxies'],doc.createNode(g.proxies))
    if(g.hidden===hidden[i]) continue
    const key=['proxy-groups',i,'hidden']
    if(g.hidden===undefined) doc.deleteIn(key)
    else doc.setIn(key,g.hidden)
  }
  const applied=doc.toJS({maxAliasCount:50})
  return {config:applied,content:doc.toString({lineWidth:0}),info,id:nodeId(applied),
    note:changed ? '新增 '+added+' · 变更 '+updated+' · 移除 '+removed :
      migrated(2) ? '已清理旧版 AI 分组的默认直连选项' : '已修复节点分组显示'}
}
async function main(){
  const mode=process.argv[2]
  const input=fs.readFileSync(0,'utf8').replace(/^\uFEFF/,'').trim()
  check(Buffer.byteLength(input)<=limit,'文件过大')
  const fresh=!fs.existsSync(file)
  check(!(fresh && mode==='exit'),'请先导入节点')
  const c=readYaml(fs.readFileSync(fresh?template:file,'utf8'))
  if(mode==='bootstrap'){
    check(fresh,'已有配置，不需要初始化')
    c.secret=require('node:crypto').randomBytes(32).toString('hex')
    c.proxies=[]
    for(const group of c['proxy-groups']){
      if(!Array.isArray(group.proxies)||group.proxies.length===0) group.proxies=['DIRECT']
    }
    save(c)
    console.log('已创建面板初始化配置。导入订阅后才会启用节点分流。')
    return
  }
  if(mode==='repair-secret'){
    check(!fresh,'配置不存在，请先初始化')
    if(repairSecret(c)) save(c)
    console.log('已检查控制器密钥。')
    return
  }
  if(fresh){c.secret=require('node:crypto').randomBytes(32).toString('hex');c.proxies=[]}
  if(mode==='exit')setExit(c,JSON.parse(input))
  else {
    check(['file','https','http'].includes(mode),'请使用导入脚本')
    const wms=process.argv[3]==='wms'
    const allowHttp=process.argv[4]==='--allow-http'
    check(mode!=='http'||allowHttp,'HTTP subscription requires explicit confirmation')
    const mapping=wms?await loadWmsMap():{hosts:{},source:'不适用'}
    const info=importNodes(mode==='file'?input:(await download(input,wms,allowHttp)).text,c,wms,mapping.hosts)
    console.log('订阅节点',info.source,'  可用节点',info.nodes,'  客户端',info.client,'  地址映射',info.mapped,'  映射来源',mapping.source,'  跳过未映射专用节点',info.skipped,'  未校验证书',info.unverified)
    if(wms && !info.client) console.log('此订阅没有可用的客户端专用节点，请核对订阅类型。')
  }
  save(c)
  // A manual subscription replacement also supersedes the scheduled source in CLI mode.
  if(mode!=='exit') fs.rmSync(path.join(root,'private','profile-state.json'),{force:true})
  console.log('配置已通过官方内核校验并保存。重启独立版后生效。')
}
if(require.main===module)main().catch(e=>{
  console.error(e.safe?e.message:'导入失败，原配置已保留。')
  process.exitCode=1
})
module.exports={importNodes,setExit,parseEgress,decodeWmsMap,loadWmsMap,repairSecret,fetchSubscription,refreshPlan,nodeId}
