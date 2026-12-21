/* Optional Zashboard quick-settings panel. Loaded by the local package's index.html. */
(() => {
  const sessionKey = 'mihomo-control-session'
  let saved = {}
  try { saved = JSON.parse(sessionStorage.getItem(sessionKey) || '{}') } catch {}
  const current = new URL(location.href)
  const params = current.searchParams
  const fromQuery = {
    helper: params.get('mihomoHelper') || saved.helper || 'http://127.0.0.1:19092',
    token: params.get('mihomoToken') || saved.token || '',
    secret: params.get('secret') || saved.secret || '',
    hostname: params.get('hostname') || saved.hostname || '127.0.0.1',
    port: params.get('port') || saved.port || '19091',
    type: params.get('type') || saved.type || 'clash'
  }
  if (!fromQuery.token || document.getElementById('mihomo-control-entry')) return
  if (!params.get('mihomoToken') && fromQuery.token) {
    for (const [name, value] of Object.entries({ mihomoHelper: fromQuery.helper, mihomoToken: fromQuery.token, secret: fromQuery.secret, hostname: fromQuery.hostname, port: fromQuery.port, type: fromQuery.type })) if (value) params.set(name, value)
    history.replaceState(null, '', current)
  }
  let sessionSaved = false
  try { sessionStorage.setItem(sessionKey, JSON.stringify(fromQuery)); sessionSaved = true } catch {}
  const helper = fromQuery.helper
  const token = fromQuery.token
  const cleanUrl = new URL(location.href)
  cleanUrl.searchParams.delete('mihomoHelper')
  cleanUrl.searchParams.delete('mihomoToken')
  cleanUrl.searchParams.delete('secret')
  window.addEventListener('load', () => setTimeout(() => history.replaceState(null, '', cleanUrl), 0), { once: true })

  const api = async (path, options = {}) => {
    const response = await fetch(`${helper}${path}`, {
      ...options,
      headers: { 'Content-Type': 'application/json', 'X-Mihomo-Control-Token': token, ...(options.headers || {}) }
    })
    const data = await response.json().catch(() => ({}))
    if (!response.ok) throw new Error(data.error || `HTTP ${response.status}`)
    return data
  }
  const css = document.createElement('style')
  css.textContent = `
    #mihomo-control-entry{position:fixed;right:18px;bottom:18px;z-index:2147483000;border:0;border-radius:999px;background:#2563eb;color:white;padding:10px 16px;font:600 14px system-ui;box-shadow:0 8px 24px #0003;cursor:pointer}
    #mihomo-control-mask{position:fixed;inset:0;z-index:2147483001;background:#0f172a80;display:flex;align-items:center;justify-content:center;padding:24px;font:14px system-ui;color:#172033}
    .mihomo-control{width:min(900px,96vw);max-height:92vh;overflow:auto;background:#f8fafc;border-radius:18px;box-shadow:0 20px 70px #0005;padding:22px}
    .mihomo-control h2{margin:0;font-size:21px}.mihomo-control h3{margin:20px 0 8px;font-size:15px}.mi-head{display:flex;align-items:center;justify-content:space-between;gap:12px}.mi-close{border:0;background:transparent;font-size:24px;cursor:pointer;color:#64748b}.mi-grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(190px,1fr));gap:10px}.mi-card{background:white;border:1px solid #dbe2ea;border-radius:12px;padding:12px}.mi-card strong{display:block;margin-bottom:5px}.mi-help{font-size:12px;color:#64748b;line-height:1.45}.mi-info{display:inline-flex;align-items:center;justify-content:center;width:16px;height:16px;border:1px solid #94a3b8;border-radius:50%;font-size:11px;color:#64748b;cursor:help}.mi-switch{width:100%;border:1px solid #cbd5e1;background:#fff;border-radius:9px;padding:8px;text-align:left;cursor:pointer}.mi-switch.on{border-color:#2563eb;background:#eff6ff;color:#1d4ed8}.mi-switch b{float:right}.mi-row{display:flex;gap:8px;align-items:center;margin:7px 0}.mi-row>*:first-child{flex:1}.mi-import-row{display:grid;gap:8px;margin:7px 0}.mi-import-row.file-row{grid-template-columns:minmax(180px,1fr) minmax(0,2fr)}.mi-import-row.url-row{grid-template-columns:minmax(0,1fr) auto}.mi-import-row>*{width:100%;min-width:0;box-sizing:border-box;flex:none}.mi-import-row.url-row .mi-button{width:auto;min-width:90px;white-space:nowrap}.mi-egress-row{display:grid;gap:8px;margin:7px 0}.mi-egress-row.type-row{grid-template-columns:minmax(0,1fr) minmax(0,1fr)}.mi-egress-row.endpoint-row{grid-template-columns:minmax(0,2fr) minmax(110px,1fr)}.mi-egress-row.auth-row{grid-template-columns:minmax(0,1fr) minmax(0,1fr) auto}.mi-egress-row>*{width:100%;min-width:0;box-sizing:border-box}.mi-egress-row .mi-button{width:auto;min-width:64px;white-space:nowrap}@media(max-width:560px){.mi-import-row.file-row,.mi-import-row.url-row,.mi-egress-row.type-row,.mi-egress-row.endpoint-row,.mi-egress-row.auth-row{grid-template-columns:1fr}.mi-import-row .mi-button,.mi-egress-row .mi-button{width:100%}}.mi-input,.mi-select,.mi-textarea{box-sizing:border-box;width:100%;border:1px solid #cbd5e1;border-radius:8px;padding:8px;background:white;color:#172033}.mi-textarea{min-height:280px;font:12px ui-monospace,Consolas,monospace;resize:vertical}.mi-button{border:1px solid #94a3b8;background:white;border-radius:8px;padding:8px 12px;cursor:pointer}.mi-button.primary{background:#2563eb;color:#fff;border-color:#2563eb}.mi-button:disabled{opacity:.5;cursor:not-allowed}.mi-status{min-height:22px;color:#475569;margin-top:10px}.mi-content>.mi-status{position:sticky;top:0;z-index:3;padding:8px 10px;margin:0 0 12px;background:#f1f5f9;border:1px solid #cbd5e1;border-radius:8px}.mi-content>.mi-status:empty{display:none}.mi-content>.mi-status.error{color:#b91c1c;background:#fef2f2;border-color:#fecaca}.mi-content>.mi-status.ok{color:#15803d;background:#f0fdf4;border-color:#bbf7d0}.mi-report{max-height:170px;overflow:auto;background:#0f172a;color:#e2e8f0;border-radius:8px;padding:9px;font:12px ui-monospace,Consolas,monospace;white-space:pre-wrap}.mi-stat-grid{display:grid;grid-template-columns:repeat(3,1fr);gap:8px;margin:10px 0}.mi-stat{border:1px solid #e2e8f0;border-radius:9px;padding:9px}.mi-stat b{display:block;font-size:18px;color:#1d4ed8}.mi-stat small{color:#64748b}.mi-table{width:100%;border-collapse:collapse;font-size:12px}.mi-table td,.mi-table th{padding:6px;border-bottom:1px solid #e2e8f0;text-align:left}.mi-table th{color:#64748b;font-weight:600}.mi-copy{float:right}.mi-network{border:1px dashed #cbd5e1;padding:10px;border-radius:9px}.mi-network .mi-row{margin:4px 0}
  `
  document.head.appendChild(css)
  const entry = document.createElement('button')
  entry.id = 'mihomo-control-entry'; entry.textContent = '⚙ 设置'
  document.body.appendChild(entry)
  let mask, state, subscriptionChanged = false
  const info = text => `<span class="mi-info" title="${text.replaceAll('"', '&quot;')}">i</span>`
  const esc = value => String(value ?? '').replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;').replaceAll('"', '&quot;')
  const message = (text, error = false) => { const node = mask?.querySelector('.mi-status'); if (node) { node.textContent = text; node.className = `mi-status ${error ? 'error' : 'ok'}` } }
  async function refresh() { state = await api('/api/state'); renderState() }
  function renderState() {
    if (!mask) return
    const root = mask.querySelector('.mi-content')
    root.querySelector('[data-setting="engine"]').className = `mi-switch ${state.engineRunning ? 'on' : ''}`
    root.querySelector('[data-setting="engine"] b').textContent = state.engineRunning ? '开' : '关'
    for (const name of ['autostart', 'stats']) {
      const button = root.querySelector(`[data-setting="${name}"]`)
      const value = name === 'stats' ? state.statsRunning : state.autostart
      button.className = `mi-switch ${value ? 'on' : ''}`; button.querySelector('b').textContent = value ? '开' : '关'
    }
    root.querySelector('.mi-engine-note').textContent = state.engineRunning ? `代理服务正在运行，Windows 系统代理已指向 127.0.0.1:${state.network?.port || 17901}。配置修改需要先关闭代理。` : '代理服务已停止，可以导入订阅或保存配置。'
    root.querySelector('[data-config-save]').disabled = state.engineRunning
    const saved = state.saved || {}
    const subscription = saved.subscription
    const subNode = root.querySelector('[data-saved-subscription]')
    if (subNode) subNode.textContent = subscription?.nodes ? `已保存订阅：${subscription.kind === 'wms' ? 'WMSXWD 专用' : 'Clash / Mihomo'} · ${subscription.nodes || 0} 个节点${(saved.aiDefault || []).length ? ` · AI 默认：${saved.aiDefault.join(' + ')}` : ''}${subscription.savedAt ? ` · ${new Date(subscription.savedAt).toLocaleString()}` : ''}` : '尚未导入节点。导入后重新开启代理服务，关闭设置即可查看节点。'
    const egress = saved.egress || {}
    const egressNode = root.querySelector('[data-saved-egress]')
    if (egressNode) { const labels = ['ISP', '住宅'].filter(name => egress[name]?.configured).map(name => `${name} 已保存（${egress[name].type || ''} ${egress[name].server}:${egress[name].port}）`); egressNode.textContent = labels.length ? labels.join(' · ') : 'ISP / 住宅代理尚未保存' }
    const network = state.network || {}
    const portInput = root.querySelector('[data-network-port]')
    if (portInput && document.activeElement !== portInput) portInput.value = network.port || 17901
    for (const [name, value] of [['tun', network.tun], ['lan', network.allowLan]]) {
      const button = root.querySelector(`[data-network="${name}"]`)
      if (button) { button.className = `mi-switch ${value ? 'on' : ''}`; button.querySelector('b').textContent = value ? '开' : '关' }
    }
  }
  async function setting(name, value) { try { const result = await api('/api/setting', { method: 'POST', body: JSON.stringify({ name, value }) }); state = result.state; renderState(); message('设置已保存') } catch (error) { message(error.message, true) } }
  async function stopBeforeEdit() {
    if (!state.engineRunning) return
    message('正在停止代理服务，以安全修改配置')
    const result = await api('/api/engine', { method: 'POST', body: JSON.stringify({ enabled: false }) })
    state = result.state
    renderState()
  }
  async function networkSetting(name, value) {
    try {
      if (name === 'port' && (!Number.isInteger(value) || value < 1 || value > 65535)) throw new Error('代理端口必须是 1 到 65535 之间的整数')
      if (name === 'tun' && value && !confirm('TUN 会接管系统路由，需要管理员权限，可能短暂改变网络。确定继续吗？')) return
      if (name === 'lan' && value && !confirm('允许局域网后，同一局域网设备可以连接本机代理端口。确定继续吗？')) return
      await stopBeforeEdit()
      const current = state.network || {}
      const result = await api('/api/network', { method:'POST', body:JSON.stringify({ port:name === 'port' ? value : current.port, tun:name === 'tun' ? value : current.tun === true, allowLan:name === 'lan' ? value : current.allowLan === true }) })
      state = result.state; renderState(); message(name === 'tun' ? 'TUN 配置已保存，重新启动代理后生效' : name === 'lan' ? '局域网接入配置已保存，重新启动代理后生效' : `代理端口已保存为 ${value}，重新启动代理后生效`)
    } catch (error) { message(error.message, true) }
  }
  async function refreshRuleStatus() {
    const status = mask?.querySelector('[data-rules-status]')
    const update = mask?.querySelector('[data-rules-update]')
    if (!status || !update) return
    try {
      const result = await api('/api/rules/check')
      update.disabled = !result.updateAvailable && !result.bootstrapAvailable
      status.textContent = result.bootstrapAvailable ? '规则版本尚未初始化，点击更新建立本地基线' : (result.updateAvailable ? '检测到新版本规则，可以更新' : '规则已经是最新')
      status.style.color = result.updateAvailable ? '#1d4ed8' : '#64748b'
    } catch (error) {
      update.disabled = true
      status.textContent = error.message
      status.style.color = '#b91c1c'
    }
  }
  function createModal() {
    mask = document.createElement('div'); mask.id = 'mihomo-control-mask'
    mask.innerHTML = `<div class="mihomo-control"><div class="mi-head"><div><h2>Mihomo 控制中心</h2><div class="mi-help">把常用操作放到这里，专业人员仍可直接编辑 config.yaml ${info('所有操作只连接本机 127.0.0.1，不会把控制接口暴露到局域网。')}</div></div><button class="mi-close">×</button></div><div class="mi-content"><div class="mi-status"></div>
      <h3>运行开关</h3><div class="mi-grid">
        <div class="mi-card"><strong>代理服务 ${info('启动或停止本工具自己的 Mihomo，并联动 Windows 系统代理。不会接管其他 VPN 客户端。')}</strong><button class="mi-switch" data-setting="engine">本机 Mihomo <b>关</b></button><div class="mi-help mi-engine-note"></div></div>
        <div class="mi-card"><strong>开机自启 ${info('写入当前 Windows 用户的启动项，不需要管理员权限。')}</strong><button class="mi-switch" data-setting="autostart">随 Windows 启动 <b>关</b></button><div class="mi-help">开机后静默启动本工具内核，需要时再打开面板。</div></div>
        <div class="mi-card"><strong>流量统计 ${info('只读采样本机连接表，收集规则未命中的域名，不会自动修改规则。')}</strong><button class="mi-switch" data-setting="stats">采样未命中域名 <b>关</b></button><div class="mi-help">报告位于 reports/traffic-stats.json。</div></div>
        <div class="mi-card"><strong>TUN 接管 ${info('让 Mihomo 接管系统路由，可覆盖没有系统代理设置的应用。需要管理员权限，默认关闭。')}</strong><button class="mi-switch" data-network="tun">TUN 模式 <b>关</b></button><div class="mi-help">保存后重启代理生效，失败时关闭该开关即可恢复普通模式。</div></div>
        <div class="mi-card"><strong>局域网连接 ${info('打开后监听 0.0.0.0，同一局域网设备可使用当前代理端口。默认关闭。')}</strong><button class="mi-switch" data-network="lan">允许局域网 <b>关</b></button><div class="mi-help">只改变 Mihomo 入站监听，不会暴露控制面板。</div></div>
        <div class="mi-card"><strong>本机代理端口 ${info('Windows 系统代理会跟随这里的端口。默认 17901，也可以改成常用的 7891。')}</strong><div class="mi-row"><input class="mi-input" type="number" min="1" max="65535" inputmode="numeric" data-network-port><button class="mi-button" data-network-port-save>保存端口</button></div><div class="mi-help">修改前会停止代理，保存后重新打开代理服务。</div></div>
        <div class="mi-card"><strong>桌面快捷方式 ${info('不会在启动时自动创建。点击后创建当前工具的快捷方式，并使用 Mihomo 图标。')}</strong><button class="mi-button" data-create-shortcut>创建 Zashboard 快捷方式</button><div class="mi-help">快捷方式只启动本目录的 MihomoLauncher.exe。</div></div>
      </div>
      <h3>订阅导入 ${info('导入前会要求代理服务停止。HTTPS 或明确确认后的 HTTP 地址只请求原地址，不跟随跳转。')}</h3><div class="mi-card"><div class="mi-import-row file-row"><select class="mi-select" data-import-kind><option value="normal">普通 Clash / Mihomo</option><option value="wms">WMSXWD 专用订阅（自动补地址映射）</option></select><input class="mi-input" type="file" accept=".yaml,.yml,text/yaml,text/plain" data-import-file></div><div class="mi-import-row url-row"><input class="mi-input" placeholder="或粘贴 HTTPS / HTTP 订阅地址" data-import-url><button class="mi-button primary" data-import>导入订阅</button></div><label class="mi-help"><input type="checkbox" data-allow-http> 我已确认 HTTP 订阅会让沿途网络看到 token 和节点凭据，仅允许本次原地址请求</label><div class="mi-help">选择 WMSXWD 后会自动读取官方 HTTPS 地址映射。导入结果会显示订阅总数、可用数和跳过原因。<div class="mi-help mi-saved" data-saved-subscription>订阅尚未保存或尚未读取</div></div></div>
      <h3>ISP / 住宅代理 ${info('保存后会加入 AI 链路可选出口。移除最后一个出口后，AI 回到 VPN 单跳。')}</h3><div class="mi-card"><div class="mi-egress-row type-row"><select class="mi-select" data-egress-name><option>ISP</option><option>住宅</option></select><select class="mi-select" data-egress-type><option value="http">HTTP</option><option value="socks5">SOCKS5</option><option value="remove">移除</option></select></div><div class="mi-egress-row endpoint-row"><input class="mi-input" placeholder="代理地址" data-egress-server><input class="mi-input" placeholder="端口" inputmode="numeric" data-egress-port></div><div class="mi-egress-row auth-row"><input class="mi-input" placeholder="用户名" data-egress-user><input class="mi-input" placeholder="密码" type="password" data-egress-pass><button class="mi-button primary" data-egress-save>保存</button></div><textarea class="mi-input" rows="3" placeholder="也可以粘贴完整代理配置、JSON、YAML 或 http://用户名:密码@地址:端口" data-egress-raw></textarea><div class="mi-row"><button class="mi-button" data-egress-parse>自动识别并填入上面的四项</button></div><div class="mi-help">凭据只写入当前用户的 private/config.yaml。保存前请停止代理服务。<div class="mi-help mi-saved" data-saved-egress>ISP / 住宅代理尚未保存</div></div></div>
      <h3>规则与分组 ${info('先检查 GitHub 规则版本，发现新版本后再更新。规则更新只替换仓库中已列出的 3 个下载规则文件，不会自动修改规则内容。')}</h3><div class="mi-card"><div class="mi-row"><button class="mi-button" data-rules-check>检查规则更新</button><button class="mi-button primary" data-rules-update disabled>立即更新规则</button><span class="mi-help" data-rules-status>尚未检查</span></div><div class="mi-row"><input class="mi-input" type="password" placeholder="私有仓库可选填 GitHub Token" data-github-token><button class="mi-button" data-github-token-save>保存 Token</button></div><div class="mi-help">公开仓库无需 Token。当前私有仓库每台电脑首次填一次，Token 只保存在本机 private/github.token。在“全部 → 节点选择”中可选所有订阅节点。选中“WMSXWD 客户端”后，可在“节点组”内切换专用节点。</div></div>
      <h3>config.yaml ${info('这里显示完整配置。保存前会用官方 Mihomo -t 校验，校验失败不会覆盖原文件。')}</h3><div class="mi-card"><textarea class="mi-textarea" data-config></textarea><div class="mi-row"><button class="mi-button" data-config-load>读取配置</button><button class="mi-button primary" data-config-save>校验并保存</button></div><div class="mi-help">保存后重新开启代理服务才会加载新配置。请勿把包含节点凭据的内容发送给他人。</div></div>
      <h3>流量统计</h3><div class="mi-card"><button class="mi-button" data-report>刷新统计</button><button class="mi-button mi-copy" data-report-copy disabled>一键复制</button><div class="mi-stat-grid" data-stat-grid><div class="mi-stat"><b>—</b><small>域名</small></div><div class="mi-stat"><b>—</b><small>未命中</small></div><div class="mi-stat"><b>—</b><small>采样次数</small></div></div><table class="mi-table"><thead><tr><th>域名</th><th>流量</th><th>连接</th><th>实际链路</th></tr></thead><tbody data-report-table><tr><td colspan="4">尚未读取报告</td></tr></tbody></table></div>
    </div></div>`
    document.body.appendChild(mask)
    const closeSettings = () => {
      mask.remove()
      mask = null
      if (subscriptionChanged && state?.engineRunning && sessionSaved) location.reload()
    }
    mask.querySelector('.mi-close').onclick = closeSettings
    mask.onclick = event => { if (event.target === mask) closeSettings() }
    mask.querySelector('[data-setting="engine"]').onclick = async () => { try { const enabled = !state.engineRunning; const result = await api('/api/engine', { method: 'POST', body: JSON.stringify({ enabled }) }); state = result.state; renderState(); message(enabled ? '代理服务已启动' : '代理服务已停止') } catch (error) { message(error.message, true) } }
    for (const name of ['autostart', 'stats']) mask.querySelector(`[data-setting="${name}"]`).onclick = () => { const current = name === 'stats' ? state.statsRunning : state.autostart; setting(name, !current) }
    for (const name of ['tun', 'lan']) mask.querySelector(`[data-network="${name}"]`).onclick = () => { const current = name === 'tun' ? state.network?.tun === true : state.network?.allowLan === true; networkSetting(name, !current) }
    mask.querySelector('[data-network-port-save]').onclick = () => networkSetting('port', Number(mask.querySelector('[data-network-port]').value))
    mask.querySelector('[data-create-shortcut]').onclick = async () => { try { const result=await api('/api/shortcut',{method:'POST',body:'{}'}); message(result.message || '已创建桌面快捷方式') } catch (error) { message(error.message, true) } }
    mask.querySelector('[data-import]').onclick = async () => { try { const file = mask.querySelector('[data-import-file]').files[0]; const url = mask.querySelector('[data-import-url]').value.trim(); if (!file && !url) throw new Error('请选择 YAML 文件或填写订阅地址'); const data = file ? await file.text() : url; let mode = 'file'; let allowHttp = false; if (!file) { const parsed = new URL(url); if (!['http:', 'https:'].includes(parsed.protocol)) throw new Error('只接受 HTTP 或 HTTPS 原始地址'); mode = parsed.protocol === 'http:' ? 'http' : 'https'; allowHttp = mode === 'http' && mask.querySelector('[data-allow-http]').checked; if (mode === 'http' && !allowHttp) throw new Error('HTTP 订阅请先勾选风险确认'); } await stopBeforeEdit(); message('正在导入，请稍候'); const result = await api('/api/import', { method: 'POST', body: JSON.stringify({ mode, kind: mask.querySelector('[data-import-kind]').value, data, allowHttp }) }); subscriptionChanged = true; mask.querySelector('[data-allow-http]').checked = false; message(`${result.message || '导入完成'}，请重新打开代理服务`); await refresh() } catch (error) { message(error.message, true) } }
    mask.querySelector('[data-egress-parse]').onclick = async () => { try { const value = await api('/api/egress/parse', { method:'POST', body:JSON.stringify({ name:mask.querySelector('[data-egress-name]').value, raw:mask.querySelector('[data-egress-raw]').value }) }); const p=value.value; mask.querySelector('[data-egress-type]').value=p.type; mask.querySelector('[data-egress-server]').value=p.server; mask.querySelector('[data-egress-port]').value=p.port; mask.querySelector('[data-egress-user]').value=p.username; mask.querySelector('[data-egress-pass]').value=p.password; message(`已识别 ${p.type.toUpperCase()} ${p.server}:${p.port}，请点击保存`) } catch (error) { message(error.message, true) } }
    mask.querySelector('[data-egress-save]').onclick = async () => { try { const type = mask.querySelector('[data-egress-type]').value; const raw = mask.querySelector('[data-egress-raw]').value.trim(); const value = raw ? { name: mask.querySelector('[data-egress-name]').value, raw } : { name: mask.querySelector('[data-egress-name]').value, type }; if (!raw && type !== 'remove') Object.assign(value, { server: mask.querySelector('[data-egress-server]').value.trim(), port: Number(mask.querySelector('[data-egress-port]').value), username: mask.querySelector('[data-egress-user]').value, password: mask.querySelector('[data-egress-pass]').value }); await stopBeforeEdit(); message('正在保存'); const result = await api('/api/egress', { method: 'POST', body: JSON.stringify(value) }); message(`${result.message || '代理服务商已保存'}，请重新打开代理服务`); await refresh() } catch (error) { message(error.message, true) } }
    mask.querySelector('[data-config-load]').onclick = async () => { try { mask.querySelector('[data-config]').value = (await api('/api/config')).content; message('配置已读取') } catch (error) { message(error.message, true) } }
    mask.querySelector('[data-config-save]').onclick = async () => { try { message('正在校验'); await api('/api/config', { method: 'POST', body: JSON.stringify({ content: mask.querySelector('[data-config]').value }) }); message('配置已校验并保存，重新启动代理后生效'); await refresh() } catch (error) { message(error.message, true) } }
    mask.querySelector('[data-rules-check]').onclick = async () => { message('正在检查 GitHub 规则版本'); await refreshRuleStatus(); }
    mask.querySelector('[data-rules-update]').onclick = async () => { try { await stopBeforeEdit(); message('正在从 GitHub 下载并校验规则'); const result=await api('/api/rules/update',{method:'POST',body:'{}'}); message(`已更新 ${result.result.files} 个规则文件，共 ${result.result.bytes} 字节。请重新打开代理服务`); await refreshRuleStatus() } catch (error) { message(error.message, true) } }
    mask.querySelector('[data-github-token-save]').onclick = async () => { try { const token=mask.querySelector('[data-github-token]').value.trim(); const result=await api('/api/rules/token',{method:'POST',body:JSON.stringify({token})}); mask.querySelector('[data-github-token]').value=''; message(result.configured?'GitHub Token 已保存在本机':'已清除本机 GitHub Token'); await refreshRuleStatus() } catch (error) { message(error.message, true) } }
         let latestReport = null
     const copyReport = async () => { if (!latestReport) throw new Error('请先刷新统计'); const text = JSON.stringify(latestReport, null, 2); if (navigator.clipboard?.writeText) await navigator.clipboard.writeText(text); else { const box = document.createElement('textarea'); box.value = text; document.body.appendChild(box); box.select(); document.execCommand('copy'); box.remove() } message('统计报告已复制，可直接发给维护者') }
     mask.querySelector('[data-report-copy]').onclick = () => copyReport().catch(error => message(error.message, true))
     mask.querySelector('[data-report]').onclick = async () => { try { const report = await api('/api/report'); if (!report) throw new Error('还没有统计报告'); latestReport = report; const domains=Array.isArray(report.domains)?report.domains:[]; const unmatched=Array.isArray(report.unmatched)?report.unmatched:[]; const values=[domains.length,unmatched.length,report.samples||0]; mask.querySelectorAll('[data-stat-grid] b').forEach((node,i)=>node.textContent=values[i]); mask.querySelector('[data-report-copy]').disabled = false; const rows=domains.slice(0,30).map(item=>{ const route=(item.routes||[]).map(value=>value.route).slice(0,2).join(' → ') || '未识别'; return `<tr><td>${esc(item.host)}</td><td>${item.total||0} B</td><td>${item.connections||0}</td><td title="${esc(route)}">${esc(route)}</td></tr>` }).join(''); mask.querySelector('[data-report-table]').innerHTML=rows||'<tr><td colspan="4">没有发现未命中的域名</td></tr>'; message(`报告已读取，共${domains.length}个域名，未命中${unmatched.length}个，链路已记录`) } catch (error) { message(error.message, true) } }
    refresh().catch(error => message(error.message, true))
    refreshRuleStatus()
  }
  entry.onclick = createModal
})()
