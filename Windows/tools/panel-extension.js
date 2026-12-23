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
  if (fromQuery.helper !== 'http://127.0.0.1:19092') return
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
  css.textContent += `
    .mi-saved,.mi-rules{display:flex;flex-wrap:wrap;align-items:center;gap:8px;margin-bottom:8px;font-size:13px;color:#64748b}
    .mi-saved span,.mi-saved.active{border-radius:7px;padding:5px 9px;background:#f1f5f9}
    .mi-saved .active,.mi-saved.active{color:#166534;background:#ecfdf5;font-weight:600}
    .mi-rules .mi-button{white-space:nowrap;padding:8px 14px}.mi-rules .mi-help{overflow-wrap:anywhere}
    .mi-rules .mi-button:disabled{background:#f1f5f9;color:#64748b;border-color:#e2e8f0;opacity:1}
    .mi-auto{border-top:1px solid #e2e8f0;margin-top:12px;padding-top:12px}
    .mi-auto label{display:block;margin:6px 0}.mi-auto summary{cursor:pointer;color:#1d4ed8}
    .mi-auto [hidden]{display:none!important}.mi-auto [type=number]{width:82px}
    [data-egress-raw]{margin-top:8px;resize:vertical}
  `
  document.head.appendChild(css)
  const entry = document.createElement('button')
  entry.id = 'mihomo-control-entry'; entry.textContent = '⚙ 设置'
  document.body.appendChild(entry)
  let mask, state, subscriptionChanged = false
  const info = text => `<span class="mi-info" title="${text.replaceAll('"', '&quot;')}">i</span>`
  const esc = value => String(value ?? '').replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;').replaceAll('"', '&quot;')
  const message = (text, error = false) => { const node = mask?.querySelector('.mi-status'); if (node) { node.textContent = text; node.className = `mi-status ${error ? 'error' : 'ok'}` } }
  async function refresh(reset = 'all') {
    const panel = mask
    const next = await api('/api/state')
    if (!panel || panel !== mask) return
    state = next
    panel.querySelector('.mi-content').inert = false
    renderState()
    const { subscription, egress = {} } = state.saved || {}
    if (reset !== 'egress') {
      const kind = panel.querySelector('[data-import-kind]')
      if (subscription?.nodes && ['wms', 'normal'].includes(subscription.kind)) kind.value = subscription.kind
      kind.onchange()
      panel.querySelector('[data-import-url]').placeholder = subscription?.nodes ? '已导入节点，粘贴新地址可替换订阅' : '或粘贴 HTTPS / HTTP 订阅地址'
    }
    if (reset !== 'subscription') {
      const provider = panel.querySelector('[data-egress-name]')
      if (reset === 'all') provider.value = !egress.ISP?.configured && egress['住宅']?.configured ? '住宅' : 'ISP'
      fillEgress(egress[provider.value])
    }
  }
  function fillEgress(p) {
    const saved = p?.configured
    mask.dataset.keepCredentials = saved ? 'yes' : 'no'
    mask.querySelector('[data-egress-type]').value = p?.type || 'http'
    mask.querySelector('[data-egress-server]').value = p?.server || ''
    mask.querySelector('[data-egress-port]').value = p?.port || ''
    const user = mask.querySelector('[data-egress-user]')
    const pass = mask.querySelector('[data-egress-pass]')
    user.value = saved ? '' : p?.username || ''
    pass.value = saved ? '' : p?.password || ''
    user.placeholder = saved && p.hasUsername !== false ? '用户名  ••••••（已保存）' : '用户名'
    pass.placeholder = saved && p.hasPassword !== false ? '密码  ••••••（已保存）' : '密码'
    mask.querySelector('[data-egress-raw]').value = ''
    mask.querySelector('[data-egress-save]').disabled = Boolean(saved)
  }
  function renderEngine(root) {
    root.querySelector('[data-setting="engine"]').className = `mi-switch ${state.engineRunning ? 'on' : ''}`
    root.querySelector('[data-setting="engine"] b').textContent = state.engineRunning ? '开' : '关'
    const note = root.querySelector('.mi-engine-note')
    const retry = root.querySelector('[data-proxy-retry]')
    retry.hidden = !state.proxyRestorePending && !state.proxyNotifyPending
    retry.textContent = state.proxyRestorePending ? '重试恢复' : '重试刷新'
    if (state.proxyRestorePending) note.textContent = '内核已停止，Windows 代理尚未恢复。已保留备份，正在重试。'
    else if (state.proxyNotifyPending) note.textContent = (state.engineRunning ? '内核运行中' : '内核已停止') + '，设置已写入，Windows 刷新失败。将自动重试。'
    else if (!state.engineRunning) note.textContent = '代理服务已停止，可以导入订阅或保存配置。'
    else if (state.windowsProxyOwned) note.textContent = `Windows 系统代理已指向 127.0.0.1:${state.network.port}。修改配置前请关闭代理。`
    else if (state.windowsProxyEnabled === false) note.textContent = '内核运行中，Windows 手动代理已关闭。'
    else if (state.windowsProxyEnabled) note.textContent = '内核运行中，Windows 正在使用其他代理。'
    else note.textContent = '内核运行中，尚未确认 Windows 代理状态。'
    // Poll only during recovery, without resetting other cards or unfinished edits.
    if (!retry.hidden && !retry.timer) {
      const panel = mask
      retry.timer = setTimeout(async () => {
        const prior = state
        const next = panel===mask && !retry.hidden && await api('/api/state').catch(()=>null)
        retry.timer = null
        if (panel!==mask || retry.hidden) return
        const warning = note.textContent
        if (next && prior===state) state=next
        renderEngine(root)
        if (retry.hidden && root.querySelector('.mi-status').textContent===warning) message('')
      }, state.proxyRestorePending ? 2500 : 10000)
    }
  }
  function renderState() {
    if (!mask) return
    const root = mask.querySelector('.mi-content')
    renderEngine(root)
    for (const name of ['autostart', 'stats']) {
      const button = root.querySelector(`[data-setting="${name}"]`)
      const value = name === 'stats' ? state.statsEnabled ?? state.statsRunning : state.autostart
      button.className = `mi-switch ${value ? 'on' : ''}`
      button.querySelector('b').textContent = !value ? '关' : name==='stats' && !state.statsRunning ? '已暂停' : '开'
    }
    root.querySelector('[data-config-save]').disabled = state.engineRunning || !root.querySelector('[data-config]').dataset.revision
    versions(mask)
    const saved = state.saved || {}
    const subscription = saved.subscription
    const kind = subscription?.kind === 'wms' ? 'WMSXWD' : subscription?.kind === 'normal' ? 'Clash / Mihomo' : '本地配置'
    const auto = state.subscriptionUpdate || {}
    const time = value => new Date(value).toLocaleString()
    root.querySelector('[data-auto-label]').textContent = auto.enabled
      ? (auto.next ? '自动更新已开启' : '自动更新已暂停') + ' · ' + kind
      : '自动更新未开启'
    root.querySelector('[data-auto-status]').textContent = auto.enabled
      ? [auto.note, '上次成功 ' + time(auto.last), auto.next ? '下次检查 ' + time(auto.next) : '请重新设置或手动重试',
        !state.engineOwned && '自动检查需启动本工具的代理服务', auto.allowHttp && '已允许明文 HTTP',
        auto.renew && '会话过期自动登录'].filter(Boolean).join(' · ')
      : '手动导入只保存节点。要定期刷新，请在下方设置。'
    root.querySelector('[data-auto-status]').style = auto.failed ? 'color:#b91c1c' : ''
    root.querySelector('[data-auto-now]').hidden = root.querySelector('[data-auto-off]').hidden = !auto.enabled
    root.querySelector('[data-auto-setup]').hidden = !!auto.enabled
    root.querySelector('[data-auto-details]').hidden = !!auto.enabled
    const subNode = root.querySelector('[data-saved-subscription]')
    subNode.className = subscription?.nodes ? 'mi-saved active' : 'mi-saved'
    subNode.textContent = subscription?.nodes ? `✓ 已导入 ${kind} · ${subscription.nodes} 个节点${subscription.savedAt ? ' · ' + new Date(subscription.savedAt).toLocaleString() : ''}` : '尚未导入订阅'
    root.querySelector('[data-saved-egress]').innerHTML = ['ISP', '住宅'].map(name => {
      const p = saved.egress?.[name]
      return p?.configured ? `<span class="active">✓ ${name} 已保存 · ${esc(String(p.type).toUpperCase())} · ${esc(p.port)}</span>` : `<span>${name} 未配置</span>`
    }).join('')
    const network = state.network || {}
    const portInput = root.querySelector('[data-network-port]')
    if (portInput && document.activeElement !== portInput) portInput.value = network.port ?? ''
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
      if (name === 'port' && [19091,19092,state.helperPort].includes(value)) throw new Error('该端口由控制器或控制中心保留，请换一个端口')
      if (name === 'tun' && value && !confirm('TUN 会接管系统路由，需要管理员权限，可能短暂改变网络。确定继续吗？')) return
      if (name === 'lan' && value && !confirm('允许局域网后，同一局域网设备可以连接本机代理端口。确定继续吗？')) return
      await stopBeforeEdit()
      const result = await api('/api/network', { method:'POST', body:JSON.stringify({ [name==='lan'?'allowLan':name]:value }) })
      state = result.state; renderState(); message(name === 'tun' ? 'TUN 配置已保存，重新启动代理后生效' : name === 'lan' ? '局域网接入配置已保存，重新启动代理后生效' : `代理端口已保存为 ${value}，重新启动代理后生效`)
    } catch (error) { message(error.message, true) }
  }
  function bindRuleButtons(panel) {
    const check = panel.querySelector('[data-rules-check]')
    const update = panel.querySelector('[data-rules-update]')
    const status = panel.querySelector('[data-rules-status]')
    let checkId
    check.onclick = async () => {
      check.disabled = update.disabled = true
      checkId = null
      status.textContent = '正在比对 GitHub 下载和分流规则…'
      try {
        if (!state?.routeUpdates) {
          status.textContent = '旧控制中心仍在运行。请关闭流量统计和代理服务，再双击 MihomoLauncher.exe 打开新版。'
          return
        }
        const result = await api('/api/rules/check')
        if (!Array.isArray(result.changed)) throw new Error('没有收到规则检查结果')
        checkId = result.checkId
        const count = result.changed.length
        update.disabled = !count || !checkId
        status.textContent = count ? '可更新 · ' + result.changed.join('、') : '可用规则已是最新'
        if (result.skipped?.length) status.textContent += ' · 已跳过未配置的 ' + result.skipped.join('、')
      } catch (error) {
        status.textContent = `检查失败，请重试 · ${error.message}`
      } finally { check.disabled = false }
    }
    update.onclick = async () => {
      if (!checkId || update.disabled || !state) return
      if (state.engineRunning && !confirm('应用规则需要停止代理，完成后请重新开启。继续更新吗？')) return
      check.disabled = update.disabled = true
      status.textContent = '正在应用并校验规则…'
      try {
        await stopBeforeEdit()
        message('')
        const { result } = await api('/api/rules/update', { method: 'POST', body: JSON.stringify({ checkId }) })
        status.textContent = `已更新 ${result.files} 项规则，重新开启代理后生效`
      } catch (error) {
        status.textContent = `更新失败 · ${error.message}`
      } finally { checkId = null; check.disabled = false }
    }
  }
  const componentNames = { app:'控制中心', launcher:'启动器', mihomo:'Mihomo', zashboard:'Zashboard' }
  const updateFailed = u => u?.failed ?? (!!u?.note && u.note !== '更新已完成')
  function versions(panel) {
    const u = state.updates
    const auto = panel.querySelector('[data-update-auto]')
    auto.checked = !!u?.auto
    auto.disabled = !u || !!u.busy
    panel.querySelector('[data-update-check]').disabled = !u || !!u.busy
    for (const channel of ['software','core']) {
      const names = channel === 'software' ? ['app','launcher'] : ['mihomo','zashboard']
      const changed = u?.available[channel] || []
      const label = panel.querySelector('[data-versions-'+channel+']')
      label.textContent = u ? names.map(k => componentNames[k]+' '+u.local[k].version+
        (changed.includes(k) ? ' → '+u.remote[k].version : '')).join('   ·   ') : '请关闭统计和代理，再双击新版启动器'
      const button = panel.querySelector('[data-install-'+channel+']')
      button.disabled = !changed.length || !!u.busy
      button.textContent = changed.length ? '更新'+changed.map(k => componentNames[k]).join('、') : '暂不可更新'
    }
    const hasUpdate = u && Object.values(u.available).some(list => list.length)
    const status = panel.querySelector('[data-update-status]')
    status.style.color = !u?.busy && updateFailed(u) ? '#b91c1c' : ''
    status.textContent = u?.busy ? '正在安装，重新打开设置可查看进度' : updateFailed(u) ? u.note :
      hasUpdate ? '更新说明\n'+u.notes : u?.note || (u?.id ? '已是最新版本' : '尚未检查软件版本')
  }

  function bindUpdates(panel) {
    const note = panel.querySelector('[data-update-status]')
    const auto = panel.querySelector('[data-update-auto]')
    auto.onchange = async () => { await setting('checkUpdates', auto.checked); versions(panel) }
    const check = panel.querySelector('[data-update-check]')
    const button = name => panel.querySelector('[data-install-'+name+']')
    const busy = () => { auto.disabled = check.disabled = button('software').disabled = button('core').disabled = true }
    async function waitForUpdate(u,changed) {
      for (let i=0; i<150; i++) {
        await new Promise(done=>setTimeout(done,1000))
        if (mask!==panel) return
        const next = await api('/api/state', { signal:AbortSignal.timeout(2500) }).catch(()=>null)
        if (mask!==panel) return
        if (!next?.updates || next.updates.busy) continue
        state=next
        renderState()
        if (updateFailed(next.updates)) return
        if (changed ? changed.every(k=>next.updates.local[k].sha===u.remote[k].sha) : next.updates.note==='更新已完成') {
          note.textContent='更新完成'+(next.engineRunning ? '，正在刷新面板' : '，请按需开启代理')
          if (next.engineRunning) location.reload()
        } else if (changed) note.textContent='更新未完成，请重新检查软件版本'
        return
      }
      note.textContent='等待超时，请重新打开设置核对版本'
      check.disabled=false
    }
    check.onclick = async () => {
      busy()
      note.textContent = '正在检查 GitHub 正式版本…'
      try {
        const next = await api('/api/update/check')
        if (mask!==panel) return
        state = next
        versions(panel)
      }
      catch (e) { check.disabled = auto.disabled = false; note.textContent = '检查失败，请重试。'+e.message }
    }
    for (const channel of ['software','core']) button(channel).onclick = async () => {
      const u = state.updates
      const changed = u.available[channel]
      if (!changed?.length || !window.confirm('将更新 '+changed.map(k=>componentNames[k]).join('、')+'。下载并校验后会短暂暂停代理，远程连接可能中断。未保存的表单会丢失。现在继续吗？')) return
      busy()
      note.textContent = '正在下载并验证签名和文件…'
      try {
        await api('/api/update/install', { method:'POST', body:JSON.stringify({channel, id:u.id, confirm:true}) })
        if (mask!==panel) return
        note.textContent = '校验已通过，正在备份并重新启动…'
        await waitForUpdate(u,changed)
      } catch (e) { note.textContent = e.message; check.disabled = auto.disabled = false }
    }
    return waitForUpdate
  }

  function setupSubscription(panel) {
    const field = name => panel.querySelector('[data-auto-' + name + ']')
    const kind = panel.querySelector('[data-import-kind]')
    const address = panel.querySelector('[data-import-url]')
    kind.onchange = () => {
      field('normal').hidden = kind.value==='wms'
      field('wms').hidden = kind.value!=='wms'
    }
    async function update(action) {
      const body = {action}
      if (action==='disable' && !window.confirm('停止定时检查并清除本机保存的订阅凭据？已导入的节点会保留。')) return
      if (action==='enable') {
        body.hours = Number(field('hours').value)
        body.kind = kind.value
        if (body.kind==='wms') {
          body.email = field('email').value.trim()
          body.password = field('password').value
          body.renew = field('renew').checked
          body.allowHttp = field('http').checked
          field('password').value = ''
        } else body.url = address.value.trim()
      }
      const busy = value => {
        for (const name of ['enable','now','off']) field(name).disabled = value
      }
      busy(true)
      message(action==='disable' ? '正在清除更新凭据…' : '正在获取并校验订阅，请稍候…')
      try {
        const result = await api('/api/subscription',{method:'POST',body:JSON.stringify(body)})
        if (mask!==panel) return
        if (action==='enable') {
          address.value = field('email').value = ''
          field('http').checked = field('renew').checked = false
          field('details').open = false
        }
        if (action!=='disable') subscriptionChanged = true
        message(result.message)
      } catch (error) {
        if (mask===panel) message(error.message,true)
      } finally {
        busy(false)
        if (mask===panel) await refresh('subscription').catch(()=>message('请重新打开设置查看结果',true))
      }
    }
    field('enable').onclick = () => update('enable')
    field('now').onclick = () => update('refresh')
    field('off').onclick = () => update('disable')
  }

  function createModal() {
    mask = document.createElement('div'); mask.id = 'mihomo-control-mask'
    mask.innerHTML = `<div class="mihomo-control"><div class="mi-head"><div><h2>Mihomo 控制中心</h2><div class="mi-help">把常用操作放到这里，专业人员仍可直接编辑 config.yaml ${info('所有操作只连接本机 127.0.0.1，不会把控制接口暴露到局域网。')}</div></div><button class="mi-close">×</button></div><div class="mi-content"><div class="mi-status"></div>
      <h3>运行开关</h3><div class="mi-grid">
        <div class="mi-card"><strong>代理服务 ${info('开关控制本机内核。下方显示 Windows 手动代理的实际状态。')}</strong><button class="mi-switch" data-setting="engine">本机 Mihomo <b>关</b></button><div class="mi-help mi-engine-note" role="status"></div><button class="mi-button" data-proxy-retry hidden>重试刷新</button></div>
        <div class="mi-card"><strong>开机自启 ${info('写入当前 Windows 用户的启动项，不需要管理员权限。')}</strong><button class="mi-switch" data-setting="autostart">随 Windows 启动 <b>关</b></button><div class="mi-help">开机后静默启动本工具内核，需要时再打开面板。</div></div>
        <div class="mi-card"><strong>流量统计 ${info('只读采样本机连接表，收集规则未命中的域名，不会自动修改规则。报告位于 reports/traffic-stats.json。')}</strong><button class="mi-switch" data-setting="stats">采样未命中域名 <b>关</b></button><div class="mi-help">代理停止时暂停采样，下次启动自动恢复。</div></div>
        <div class="mi-card"><strong>TUN 接管 ${info('让 Mihomo 接管系统路由，可覆盖没有系统代理设置的应用。需要管理员权限，默认关闭。')}</strong><button class="mi-switch" data-network="tun">TUN 模式 <b>关</b></button><div class="mi-help">保存后重启代理生效，失败时关闭该开关即可恢复普通模式。</div></div>
        <div class="mi-card"><strong>局域网连接 ${info('打开后监听 0.0.0.0，同一局域网设备可使用当前代理端口。默认关闭。')}</strong><button class="mi-switch" data-network="lan">允许局域网 <b>关</b></button><div class="mi-help">只改变 Mihomo 入站监听，不会暴露控制面板。</div></div>
        <div class="mi-card"><strong>本机代理端口 ${info('Windows 系统代理会跟随这里的端口。默认 17901，也可以改成常用的 7891。')}</strong><div class="mi-row"><input class="mi-input" type="number" min="1" max="65535" inputmode="numeric" data-network-port><button class="mi-button" data-network-port-save>保存端口</button></div><div class="mi-help">修改前会停止代理，保存后重新打开代理服务。</div></div>
        <div class="mi-card"><strong>桌面快捷方式 ${info('不会在启动时自动创建。点击后创建当前工具的快捷方式，并使用 Mihomo 图标。')}</strong><button class="mi-button" data-create-shortcut>创建 Zashboard 快捷方式</button><div class="mi-help">快捷方式只启动本目录的 MihomoLauncher.exe。</div></div>
      </div>
      <h3>订阅导入 ${info('一次性导入不保存链接。手动更换订阅后，原自动更新将关闭。')}</h3>
      <div class="mi-card">
        <div class="mi-saved" data-saved-subscription aria-live="polite">正在读取订阅…</div>
        <div class="mi-import-row file-row"><select class="mi-select" data-import-kind aria-label="订阅类型"><option value="normal">普通 Clash / Mihomo</option><option value="wms">WMSXWD 专用订阅（自动补地址映射）</option></select><input class="mi-input" type="file" accept=".yaml,.yml,text/yaml,text/plain" data-import-file></div>
        <div class="mi-import-row url-row"><input class="mi-input" type="password" autocomplete="off" placeholder="或粘贴 HTTPS / HTTP 订阅地址" aria-label="订阅地址" data-import-url><button class="mi-button primary" data-import>导入订阅</button></div>
        <label class="mi-help"><input type="checkbox" data-allow-http> 我已确认 HTTP 订阅会让沿途网络看到 token 和节点凭据，仅允许本次原地址请求</label>
        <div class="mi-auto">
          <div class="mi-rules"><b data-auto-label>自动更新未开启</b>
            <button class="mi-button" data-auto-now hidden>立即刷新</button>
            <button class="mi-button" data-auto-off hidden>关闭并清除凭据</button>
          </div>
          <div data-auto-status class="mi-help" role="status"></div>
          <details data-auto-details>
            <summary data-auto-setup>设置自动更新</summary>
            <div data-auto-wms hidden>
              <div class="mi-egress-row type-row">
                <input class="mi-input" type="email" autocomplete="off" aria-label="WMSXWD 邮箱" placeholder="WMSXWD 邮箱" data-auto-email>
                <input class="mi-input" type="password" autocomplete="new-password" aria-label="WMSXWD 密码" placeholder="WMSXWD 密码" data-auto-password>
              </div>
              <div class="mi-help">通过 ali.xiajunhuagong.cn 登录，每次向服务商领取新链接。默认只加密保存登录会话。</div>
              <label class="mi-help"><input type="checkbox" data-auto-renew> 同时加密保存邮箱和密码，会话过期时自动重新登录</label>
              <label class="mi-help"><input type="checkbox" data-auto-http> 允许本次及以后直连服务商返回的 HTTP 原址。沿途网络可读取订阅令牌和节点凭据。</label>
            </div>
            <div class="mi-help" data-auto-normal>在上方填写可重复使用的 HTTPS 订阅地址。WMSXWD 请先切换上方的订阅类型。</div>
            <div class="mi-rules"><label>每 <input class="mi-input" type="number" min="1" max="168" value="3" data-auto-hours> 小时检查</label>
              <button class="mi-button primary" data-auto-enable>立即更新并开启</button></div>
            <div class="mi-help">仅当前 Windows 用户加密保存会话或链接。服务运行时自动检查，服务商建议更短间隔时采用较短值。更新节点后热加载，保留 ISP、住宅代理和分流规则。</div>
          </details>
        </div>
      </div>
      <h3>ISP / 住宅代理 ${info('保存后可在 AI 链路选择出口。移除最后一个出口后，AI 回到 VPN 单跳。')}</h3>
      <div class="mi-card" data-egress-form>
        <div class="mi-saved" data-saved-egress aria-live="polite">正在读取代理…</div>
        <div class="mi-egress-row type-row"><select class="mi-select" data-egress-name aria-label="出口"><option>ISP</option><option>住宅</option></select><select class="mi-select" data-egress-type aria-label="协议"><option value="http">HTTP</option><option value="socks5">SOCKS5</option><option value="remove">移除</option></select></div>
        <div class="mi-egress-row endpoint-row"><input class="mi-input" placeholder="代理地址" aria-label="代理地址" data-egress-server><input class="mi-input" placeholder="端口" aria-label="端口" inputmode="numeric" data-egress-port></div>
        <div class="mi-egress-row auth-row"><input class="mi-input" placeholder="用户名" aria-label="用户名" autocomplete="off" data-egress-user><input class="mi-input" placeholder="密码" aria-label="密码" autocomplete="new-password" type="password" data-egress-pass><button class="mi-button primary" data-egress-save disabled>保存</button></div>
        <div class="mi-help">带掩码的凭据留空即可保留。修改地址或端口时请重新填写。</div>
        <textarea class="mi-input" rows="2" placeholder="或粘贴完整代理配置、JSON、YAML 或代理链接" aria-label="完整代理配置" data-egress-raw></textarea>
        <div class="mi-row"><button class="mi-button" data-egress-parse>自动识别并填入</button></div>
      </div>
      <h3>规则与分组 ${info('检查直连、下载、ISP、住宅和 AI 规则。确认更新后合并到本机 config.yaml，保留个人配置。未配置的出口会跳过。')}</h3>
      <div class="mi-card">
        <div class="mi-rules"><button class="mi-button" data-rules-check>检查规则更新</button><button class="mi-button primary" data-rules-update disabled>立即更新规则</button><span role="status" class="mi-help" data-rules-status>尚未检查</span></div>
        <div class="mi-help">在“全部 → 节点选择”中可选所有订阅节点。选中“WMSXWD 客户端”后，可在“节点组”内切换专用节点。</div>
      </div>
      <h3>软件更新 ${info('软件和内核按组件下载。签名校验完成后才会暂停代理，保留订阅、出口、端口和规则。启动检查不会自动安装。')}</h3>
      <div class="mi-card">
        <div class="mi-row"><button class="mi-button" data-update-check disabled>检查软件和内核更新</button><label class="mi-help"><input type="checkbox" data-update-auto disabled> 启动时自动检查</label></div>
        <div class="mi-row"><span class="mi-help" style="flex:1" data-versions-software></span><button class="mi-button" data-install-software disabled>更新软件</button></div>
        <div class="mi-row"><span class="mi-help" style="flex:1" data-versions-core></span><button class="mi-button" data-install-core disabled>更新内核与面板</button></div>
        <div role="status" class="mi-help" style="white-space:pre-line" data-update-status>尚未检查软件版本</div>
      </div>
      <h3>config.yaml ${info('这里显示完整配置。保存前会用官方 Mihomo -t 校验，校验失败不会覆盖原文件。')}</h3><div class="mi-card"><textarea class="mi-textarea" data-config></textarea><div class="mi-row"><button class="mi-button" data-config-load>读取配置</button><button class="mi-button primary" data-config-save>校验并保存</button></div><div class="mi-help">保存后重新开启代理服务才会加载新配置。请勿把包含节点凭据的内容发送给他人。</div></div>
      <h3>流量统计 ${info('按域名和线路分别汇总。ISP 或住宅为内核上报的出口名。两段没有共用的连接 ID，只能根据同一次采样推断前置节点。')}</h3>
      <div class="mi-card">
        <button class="mi-button" data-report>刷新统计</button>
        <button class="mi-button mi-copy" data-report-copy disabled>复制脱敏报告</button>
        <div class="mi-stat-grid" data-stat-grid><div class="mi-stat"><b>—</b><small>域名</small></div><div class="mi-stat"><b>—</b><small>未命中</small></div><div class="mi-stat"><b>—</b><small>采样次数</small></div></div>
        <div class="mi-help">按流量显示前 30 个域名的各条线路。复制包含全部统计域名，分享前请检查访问记录。</div>
        <div style="overflow:auto;max-height:360px"><table class="mi-table"><thead><tr><th>域名</th><th>VPN 节点</th><th>出口</th><th>链路</th><th>流量</th><th>连接</th></tr></thead>
        <tbody data-report-table><tr><td colspan="6">尚未读取报告</td></tr></tbody></table></div>
      </div>
    </div></div>`
    document.body.appendChild(mask)
    mask.querySelector('.mi-content').inert = true
    const closeSettings = () => {
      mask.remove()
      mask = null
      if (subscriptionChanged && state?.engineRunning && sessionSaved) location.reload()
    }
    mask.querySelector('.mi-close').onclick = closeSettings
    mask.onclick = event => { if (event.target === mask) closeSettings() }
    const engineButton = mask.querySelector('[data-setting="engine"]')
    const retry = mask.querySelector('[data-proxy-retry]')
    retry.onclick = async () => {
      retry.disabled = true
      try {
        state = (await api('/api/proxy/retry', { method:'POST', body:'{}' })).state
        renderState()
        message(retry.hidden ? '已重新确认 Windows 代理设置' : mask?.querySelector('.mi-engine-note').textContent, !retry.hidden)
      } catch (error) { message(error.message, true) }
      finally { retry.disabled = false }
    }
    engineButton.onclick = async () => {
      if (!state || engineButton.disabled) return
      engineButton.disabled = true
      const enabled = !state.engineRunning
      message(enabled ? '正在启动代理服务…' : '正在停止服务并恢复 Windows 代理设置…')
      try {
        const result = await api('/api/engine', { method: 'POST', body: JSON.stringify({ enabled }) })
        state = result.state
        renderState()
        if (state.proxyNotifyPending || (enabled && !state.windowsProxyOwned)) message(mask?.querySelector('.mi-engine-note').textContent, true)
        else if (enabled) message('代理服务已启动')
        else if (state.windowsProxyEnabled === false) message('代理服务和 Windows 手动代理已关闭')
        else if (state.windowsProxyEnabled) message('代理服务已停止，Windows 手动代理仍开启，请检查原代理设置')
        else message('代理服务已停止，未能确认 Windows 手动代理状态')
      } catch (error) {
        try { state = await api('/api/state'); renderState() } catch {}
        message(state?.proxyRestorePending ? mask?.querySelector('.mi-engine-note').textContent : error.message, true)
      } finally { engineButton.disabled = false }
    }
    for (const name of ['autostart', 'stats']) mask.querySelector(`[data-setting="${name}"]`).onclick = () => {
      const current = name === 'stats' ? state.statsEnabled ?? state.statsRunning : state.autostart
      return setting(name, !current)
    }
    for (const name of ['tun', 'lan']) mask.querySelector(`[data-network="${name}"]`).onclick = () => { const current = name === 'tun' ? state.network?.tun === true : state.network?.allowLan === true; networkSetting(name, !current) }
    mask.querySelector('[data-network-port-save]').onclick = () => networkSetting('port', Number(mask.querySelector('[data-network-port]').value))
    mask.querySelector('[data-create-shortcut]').onclick = async () => { try { const result=await api('/api/shortcut',{method:'POST',body:'{}'}); message(result.message || '已创建桌面快捷方式') } catch (error) { message(error.message, true) } }
    setupSubscription(mask)
    mask.querySelector('[data-import]').onclick = async () => { try { if (state?.subscriptionUpdate?.enabled && !window.confirm('导入成功后会关闭原自动更新并清除旧凭据，继续吗？')) return; const file = mask.querySelector('[data-import-file]').files[0]; const url = mask.querySelector('[data-import-url]').value.trim(); if (!file && !url) throw new Error('请选择 YAML 文件或填写订阅地址'); const data = file ? await file.text() : url; let mode = 'file'; let allowHttp = false; if (!file) { const parsed = new URL(url); if (!['http:', 'https:'].includes(parsed.protocol)) throw new Error('只接受 HTTP 或 HTTPS 原始地址'); mode = parsed.protocol === 'http:' ? 'http' : 'https'; allowHttp = mode === 'http' && mask.querySelector('[data-allow-http]').checked; if (mode === 'http' && !allowHttp) throw new Error('HTTP 订阅请先勾选风险确认'); } await stopBeforeEdit(); message('正在导入，请稍候'); const result = await api('/api/import', { method: 'POST', body: JSON.stringify({ mode, kind: mask.querySelector('[data-import-kind]').value, data, allowHttp }) }); subscriptionChanged = true; if (!mask) return; mask.querySelector('[data-import-url]').value = ''; mask.querySelector('[data-import-file]').value = ''; mask.querySelector('[data-allow-http]').checked = false; message(`${result.message || '导入完成'}，请重新打开代理服务`); await refresh('subscription') } catch (error) { message(error.message, true) } }
    const provider = mask.querySelector('[data-egress-name]')
    const raw = mask.querySelector('[data-egress-raw]')
    const save = mask.querySelector('[data-egress-save]')
    let editedAfterPaste = false
    provider.onchange = () => fillEgress(state?.saved?.egress?.[provider.value])
    mask.querySelector('[data-egress-form]').oninput = event => {
      editedAfterPaste = event.target !== raw && Boolean(raw.value.trim())
      if (event.target !== provider) save.disabled = false
    }
    mask.querySelector('[data-egress-parse]').onclick = async () => {
      const name = provider.value
      const text = raw.value
      try {
        const { value } = await api('/api/egress/parse', { method: 'POST', body: JSON.stringify({ name, raw: text }) })
        if (!mask?.contains(raw) || provider.value !== name || raw.value !== text) return
        fillEgress(value)
        message(`已识别 ${value.type.toUpperCase()} ${value.server}:${value.port}，请核对后保存`)
      } catch (error) { message(error.message, true) }
    }
    save.onclick = async () => {
      const name = provider.value
      const type = mask.querySelector('[data-egress-type]').value
      if (editedAfterPaste && raw.value.trim() && type !== 'remove') return message('完整配置与表单同时有改动。请先清空完整配置，或点击自动识别后再修改。', true)
      const value = { name, type }
      if (type !== 'remove' && raw.value.trim()) {
        value.raw = raw.value.trim()
      } else if (type !== 'remove') {
        value.server = mask.querySelector('[data-egress-server]').value.trim()
        value.port = Number(mask.querySelector('[data-egress-port]').value)
        value.username = mask.querySelector('[data-egress-user]').value
        value.password = mask.querySelector('[data-egress-pass]').value
        const old = state.saved?.egress?.[name]
        if (old && mask.dataset.keepCredentials === 'yes') {
          value.keepCredentials = old.server === value.server && old.port === value.port
          if (!value.keepCredentials && ((old.hasUsername !== false && !value.username) || (old.hasPassword !== false && !value.password))) {
            return message('地址或端口已更改，请重新填入用户名和密码', true)
          }
        }
      }
      save.disabled = true
      try {
        await stopBeforeEdit()
        message('正在保存')
        const result = await api('/api/egress', { method: 'POST', body: JSON.stringify(value) })
        message(`${result.message || '已保存'}，请重新打开代理服务`)
        await refresh('egress')
      } catch (error) { save.disabled = false; message(error.message, true) }
    }
    const editor=mask.querySelector('[data-config]')
    mask.querySelector('[data-config-load]').onclick = async () => {
      try {
        const {content,revision}=await api('/api/config')
        if (!mask?.contains(editor)) return
        editor.value=content
        editor.dataset.revision=revision
        renderState()
        message('配置已读取')
      } catch (error) { message(error.message,true) }
    }
    mask.querySelector('[data-config-save]').onclick = async () => {
      try {
        message('正在校验')
        const result=await api('/api/config',{method:'POST', body:JSON.stringify({content:editor.value,revision:editor.dataset.revision})})
        if (!mask?.contains(editor)) return
        editor.dataset.revision=result.revision
        message('配置已校验并保存，重新启动代理后生效')
        await refresh()
      } catch (error) { message(error.message,true) }
    }
    bindRuleButtons(mask)
    const waitForUpdate=bindUpdates(mask)
    let latestReport=null
    const opened=mask
    opened.querySelector('[data-report-copy]').onclick=async()=>{
      try {
        if (!latestReport) throw new Error('请先刷新统计')
        const text=JSON.stringify(latestReport,null,2)
        if(navigator.clipboard?.writeText) await navigator.clipboard.writeText(text)
        else {
          const box=document.createElement('textarea')
          box.value=text
          document.body.appendChild(box)
          try {
            box.select()
            if (!document.execCommand('copy')) throw new Error('无法复制，请允许访问剪贴板')
          } finally { box.remove() }
        }
        message('统计已复制，包含访问域名，分享前请检查')
      } catch(error) { message(error.message,true) }
    }
    opened.querySelector('[data-report]').onclick=async()=>{
      const copy=opened.querySelector('[data-report-copy]')
      copy.disabled=true
      latestReport=null
      try {
        const report=await api('/api/report')
        if(mask!==opened) return
        if(!report) throw new Error('还没有统计报告')
        const {domains,unmatched,samples,legacy,evicted}=report
        const values=[domains.length,unmatched.length,samples]
        opened.querySelectorAll('[data-stat-grid] b').forEach((node,i)=>node.textContent=values[i])
        const rows=domains.slice(0,30).flatMap(item=>{
          const routes=legacy || !item.routes?.length ? [{kind:'未核实',download:item.total,upload:0,connections:item.connections}] : item.routes
          return routes.map(r=>{
            const size=r.download+r.upload
            const bytes=size<1024 ? size+' B' : size<1048576 ? (size/1024).toFixed(1)+' KiB' : (size/1048576).toFixed(1)+' MiB'
            const cells=[item.host,r.vpn || '—',r.exit || '—',r.kind,bytes,r.connections]
            return '<tr>'+cells.map(v=>'<td>'+esc(v)+'</td>').join('')+'</tr>'
          })
        })
        opened.querySelector('[data-report-table]').innerHTML=rows.join('') || '<tr><td colspan="6">未采样到域名</td></tr>'
        // Only export domain counters and the fixed route categories. No user-defined labels.
        latestReport={samples,evicted,domains:domains.map(({host,total,connections,unmatchedConnections,routes})=>({
          host,total,connections,unmatchedConnections,
          routes:legacy ? [] : routes.map(({kind,exit,download,upload,connections})=>({kind,exit,download,upload,connections}))
        })),unmatched:domains.filter(d=>d.unmatchedConnections).map(d=>d.host)}
        copy.disabled=false
        message((legacy?'旧报告未包含可靠链路，开启统计后可重新采样。':'')+'共 '+domains.length+' 个域名，未命中 '+unmatched.length+' 个'+(evicted?'，已移除 '+evicted+' 条旧记录':''))
      } catch(error) { if(mask===opened) message(error.message,true) }
    }
    refresh().then(async () => {
      if (opened !== mask) return
      if (state?.updates?.busy) return waitForUpdate()
      if (!state?.updates?.auto || state.updates.id) return
      for (let i=0;i<6;i++) {
        await new Promise(done=>setTimeout(done,5000))
        if (opened !== mask || state.updates.id || opened.querySelector('[data-update-check]').disabled) return
        const next = await api('/api/state')
        if (opened !== mask) return
        state = next
        versions(opened)
        if (next.updates.id || next.updates.note) return
      }
    }).catch(error => {
      if (mask===opened) message(error.message + '，请关闭设置后重试', true)
    })
  }
  entry.onclick = createModal
})()
