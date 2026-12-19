# 当前验收记录

日期：2026-12-19

本记录区分**已通过的源码与构建检查**和**尚未执行的真实 GUI 运行验收**。源码通过测试不代表当前发布构建已经完成运行验收；旧版运行结果也不能替代新版验收。

## Windows x64 试用交付（2026-12-19）

- 通过 282 项带 GUI 的库测试、144 项无 GUI 测试及单独的 Windows PAC 求值测试。本轮跳过真实配置回放。两种构建的 Clippy、格式检查和发布版构建通过。
- 在随机回环端口验证 IPv4 和 IPv6 的监听归属。模拟代理进程变化后，普通入口和关联控制器的入口均在握手前停止。模拟控制器归属变化时，核验没有发出连接表请求。
- 无窗口渲染检查覆盖「打开试用窗口」及常规入口的互斥显示。使用模拟的旧入口和前置 VPN 检查 Edge 启动参数，确认试用使用前置 VPN 和临时 HTTPS 端口，浏览器资料目录与常规窗口分开。
- 发布版在隔离目录执行 `--version` 返回 `mihomo-dock 0.1.0`。压缩包内的程序、使用说明、迁移说明及第三方声明逐项校验通过。程序 SHA-256 为 `2818506737a26415cbd1b2b18b8f3f81c5d22b9107e2f7a9b2a5ada09ce5dbea`。
- 本轮未打开实际 Edge 窗口、请求公网 AI 站点、切换系统代理或停用旧托盘。真实 VPN 与 ISP 的结果来自下方注明版本的历史测试。

## 迁移版隔离验收（2026-12-19）

本轮使用随机回环端口、模拟 VPN 与 ISP。测试构建把 Windows 代理写入替换为线程内状态，恢复记录使用临时文件。未运行发布程序或接管真实 `7891`。

| 检查 | 结果 |
| --- | --- |
| 迁移与恢复 | OpenAI 两个域名预检失败时不接入。接入后模拟二跳中断和撤销授权，均撤回临时脚本。成功时保持接入，模拟 VPN 离线与换进程后暂停，重新授权才恢复 |
| 兼容入口 | 同一临时端口接收 HTTP CONNECT、SOCKS5 域名 CONNECT，切换线路即时反映到两个入口。端口占用或指回上游时拒绝启用，拒绝 UDP、BIND 和 IP 字面量。关闭后临时端口可重新绑定 |
| 依赖检查 | 同一进程两条回环连接按 PID 去重。环境变量只识别指向本机旧端口的项。发现候选时排除 Dock 自己的监听 |
| Windows 脚本 | WinHTTP 对临时回环脚本求值通过，另验证 `*.openai.com` 绕过项会导致 API 路由检查失败。未安装系统脚本 |

GUI 常规测试 280 项、单独执行的 Windows PAC 测试 1 项、无 GUI 测试 144 项通过。未运行依赖本机配置的真实规则回放。实际系统接入、旧守卫处置、真实 VPN 重连与停用旧端口后的应用验收仍保留在[迁移步骤](MIGRATION.md)中。

## 增强版真实 VPN 与 ISP 验收（2026-12-19）

**ChatGPT 的主要 HTTPS 链路可独立使用。暂不关闭旧托盘。** 测试基于 `f337601` 的源码副本，只增加临时测试入口。第一轮在内存中移除旧代理进程和配置的选路信息，第二轮使用「试用单 VPN」的实际转发逻辑。两轮均直接连接 WMSXWD，再经已有的 SOCKS5 ISP 访问目标。代理认证信息只用于本次测试，未保存进 Dock。

| 测试 | 实测结果 |
| --- | --- |
| 独立转发 | 19 次请求均核验了 WMSXWD 实际节点，通过 TLS 校验并收到 HTTP 响应 |
| 单 VPN 试用 | 16 次中 15 次完成同样的核验与响应，`cursorapi.com` 裸域名未建成隧道 |
| 出口 IP | 上述请求中 9 个主机名共 12 次返回可解析的出口地址，全部匹配 ISP。未回显地址的请求只记录隧道、证书和响应结果 |
| ChatGPT | 首页返回 200。网页、API、认证、静态资源与文件域名均回显预期 ISP 地址。未携带密钥请求 `/v1/models` 返回 401 |
| 应用代理 | 单独为 curl 子进程指定 `HTTPS_PROXY`，ChatGPT 回显 ISP。Cursor 与 Windsurf 首页 HEAD 分别返回 200、308，均核验节点和证书 |
| 下载及普通网站 | WinHTTP 在回环地址对临时脚本求值，19 个下载例外、普通网站样例均选回 WMSXWD，回环地址直连。未下载文件或安装系统 PAC |
| 失败保护 | 关闭增强时 Cursor 返回 502。启用增强后其首页返回 200。撤销连接核验授权后，两个测试入口分别对 Cursor 和 ChatGPT 返回 502。关闭临时入口后旧入口的 ChatGPT 回显仍匹配 ISP |

旧规则覆盖缺口中的 18 个后缀各选一个主机实测，17 个完成 TLS 并收到 HTTP 响应，包括 `api2.cursor.sh`、`api.githubcopilot.com` 和 `api.groq.com`。Grok、Sora、Claude 官网 `claude.com` 及 Groq API 域名回显的出口均匹配 ISP。

- `cursorapi.com` 裸域名在新版的二级代理握手阶段失败，入口返回 502。旧入口先接受 CONNECT，随后 TLS 连接被重置。两边的 Cursor 官网或实际服务地址需与裸域名分开判断，`api2.cursor.sh` 在两边均返回 200。
- 新旧入口对 `claude.ai` 和 `x.ai` 首页均返回 403，对 `api.githubcopilot.com` 和 `cursor-cdn.com` 根路径均返回 404。只能确认该请求到达站点，无法据此判断登录后功能。Cursor 和 Windsurf 的出口查询没有返回可解析地址，另用首页请求核对了连通性。
- 测试前后系统代理仍为旧入口，PAC 未设置，监听进程保持不变。当前仍有应用使用旧端口，测试终端也继承了指向旧端口的代理变量。旧守卫和自动拉起脚本均在运行。旧混合端口的 SOCKS、UDP 以及附加 HTTP 和 Shadowsocks 入口需要单独评估。

未启动发布版 GUI、操作登录态、调用模型、断开 VPN 或关闭旧托盘。系统 PAC 实际接管、VPN 重连、应用重启及旧入口停用后的恢复仍待[迁移验收](MIGRATION.md)。

## 纯 Rust 增强分流与本机规则回放（2026-12-19）

预设版本 `2026-12-19.1`，覆盖 21 个服务、103 个域名后缀与 19 个下载例外。只读访问本机控制器，在内存中移除旧托盘的配置和监听信息。旧托盘有 3,252 条启用规则，WMSXWD 有 325 条。两者均处于规则模式、TUN 关闭。WMSXWD 的 3 份本地 MRS 通过元数据与解析检查。

| 按预设后缀统计 | 可尝试经 VPN 走第二跳 | 仍待判定 |
| --- | ---: | ---: |
| 仅使用 WMSXWD，默认判断 | 59 | 44 |
| 仅使用 WMSXWD，显式开启增强 | 102 | 1 |

43 个新增候选涵盖全部 18 个旧托盘能确认走代理、移除后默认无法判定的后缀，包括 `cursor.com`、`grok.com`、`sora.com` 和 `chatgpt.livekit.cloud`。仅 `oaistatsig.com` 未使用增强例外。ChatGPT 网页与 API 在默认模式下已能判定为代理。数字只反映这次快照的判断结果，不能据此认定所有子域名、真实出口或应用均已验证。

- GUI 常规测试 275 项、单独执行的 Windows PAC 求值与真实规则回放 2 项、无 GUI 测试 143 项通过。两种构建均通过严格 Clippy 检查。回环测试覆盖授权、节点核验、直连和拒绝、下载例外、非 443 端口、错误规则集及撤销。
- 本轮未启动发布程序、未拨真实 ISP、未切换系统代理。验收后 Windows 手动代理仍指向旧端口，未设置 PAC，两个代理及两个控制器的监听进程保持不变。
- 后续的增强版实测见本页首节。下面保留较早构建的验收结果供对照。

## WMSXWD 与真实 SOCKS5 ISP 的隔离验收（2026-12-19）

**ChatGPT 的主要 HTTPS 链路通过。整机暂时保留旧托盘。** 基于 `0f36d72` 的转发代码，在独立测试进程中使用临时回环入口。仅在内存中模拟 Windows 已指向 WMSXWD，移除旧内核和旧配置的选路信息。原 ISP 仅用作本次测试的第二跳，未保存进 Dock。旧入口单独用作出口对照。

- 每次双跳均先在 WMSXWD 连接表中核对本次套接字的节点，再进行 ISP 认证。新旧入口访问 ChatGPT 的出口回显相同，且匹配配置的 ISP 地址。新版访问首页返回 200，未带密钥访问 `/v1/models` 返回 401。另用 .NET 客户端复测 ChatGPT，核验和出口均通过。
- WinHTTP 对临时 PAC 求值，测试客户端显式使用返回的代理。`chatgpt.com`、`api.openai.com`、`auth.openai.com`、`cdn.oaistatic.com`、`files.oaiusercontent.com` 的 `/cdn-cgi/trace` 均通过 TLS，返回 200 并回显 ISP 地址。17 个下载域名及普通站点样例均选回 WMSXWD，仅检查选路，未下载文件。
- 只读对比 91 个预设域名后缀，单用 WMSXWD 可确认 57 个走代理，另有 34 个无法判定，其中 17 个在旧内核中判定为代理。这个数字反映 Dock 的判定能力，不能推断 VPN 实际会如何处理未知域名。选择 ISP 后，实测 `cursor.com`、`grok.com`、`sora.com` 和 `chatgpt.livekit.cloud` 的 CONNECT 均被本地入口以 502 拦截。此环境下撤回核验授权后，ChatGPT 同样被拦截。
- 两层内核保持规则模式，TUN 均关闭。Windows 手动代理仍使用旧入口，多个应用仍连接该端口。未改系统设置、停旧服务、操作 GUI、使用登录态或调用模型。跨应用切换、VPN 重连和旧入口退出后的恢复仍待验收。旧入口的通用 SOCKS、UDP 和其他附加监听也不在 Dock 的 HTTPS 转发范围内。

已移除临时公网探测代码。[只读验收](MIGRATION.md#开发验收)可重复核对预设规则差异和 Windows 选路，不会发起上述公网请求。

## 普通 VPN 的 Windows 系统接入（2026-12-19）

- WinHTTP 对临时回环 PAC 求值。验证两套原有 HTTP 手动代理及 Windows 原本无代理、另选 HTTP 或 SOCKS5 入口的情形。覆盖预设 AI 域名、下载清单、普通站点、相似域名、不同端口、内网和 IPv6 回环绕过。断言 Windows 返回的代理类型和地址，未向被测域名发送请求。
- 验证外部 PAC、仅自动发现、端口不符和复杂绕过项被拒绝。用模拟 Windows 设置验证接入标记、外部变更检测及退出还原逻辑。验证普通入口无法沿用已更换进程、协议或控制器的接入授权。无窗口界面测试覆盖小窗口中的普通 VPN 二次确认。
- 用模拟控制器验证规则优先级、全局组选择和直连模式。切换 TUN 上报值不改变代理组选择。只读检查本机两层内核时，两者均为规则模式且 TUN 关闭。模拟只保留前置 VPN 时，ChatGPT 网页和 API 都判定为代理。Cursor 和 Grok 仍有未判定的规则。
- GUI 构建通过 267 项常规测试和 2 项环境检查，基础构建通过 143 项测试，格式检查与两种构建的严格 Clippy 均通过。独立构建 `VPN-System/Mihomo-Dock.exe` 共 6,794,752 字节，SHA-256 为 `43854f08d7647b3f5e4c64619ee81d870a0959f224e8bf3913637bded12c8dcc`。
- 未开启实机系统接入、改变原有代理、启动 GUI 或开关 TUN。普通 VPN 的真实公网出口、应用是否遵循 PAC 和系统写入后的实际恢复仍待实机验收。详见[接入范围](../README.md#windows-系统接入)。

## 单个 Dock 托盘与常用 VPN（2026-12-19）

- 在没有旧配置、没有控制器、没有旧托盘进程的测试数据下，验证了手动指定本机 HTTP 和 SOCKS5 入口。回环测试覆盖两跳协议的四种组合、认证和免认证。端口归属不符时，对端没有收到握手字节。手动入口只在本次运行有效，不能证明 VPN 对二级地址的实际选路。
- 旧托盘与 VPN 对目标的规则不同时，独立试用只采用 VPN 的规则。模拟的 ChatGPT 网页和 API 隧道均在发送二级认证前核验实际连接，结束试用会断开试用隧道，常规入口仍可用。无窗口界面测试覆盖试用、授权撤销和长节点名。方案参考了 [mihomo-tool](https://github.com/huc-a/mihomo-tool) 的多入口设计和 [SwitchyOmega](https://github.com/FelisCatus/SwitchyOmega/wiki/FAQ) 的独立代理设置。
- 对照 Mihomo 的[端口规则](https://github.com/MetaCubeX/mihomo/blob/v1.19.33/rules/common/port.go)、[区间解析](https://github.com/MetaCubeX/mihomo/blob/v1.19.33/common/utils/ranges.go)和[节点顺序](https://github.com/MetaCubeX/mihomo/blob/v1.19.33/constant/adapters.go#L88-L94)验证匹配与显示。列表、范围和首条命中顺序有单测，无法安全解析的输入暂停推断。
- 在 WinHTTP 默认缓存下复现同一主机先访问 8443 再访问 443 时的代理误选。改为按域名交给 Dock，再按 CONNECT 端口决定是否追加第二跳。两套本机代理地址均通过全部预设域名、下载清单和端口顺序检查。测试只使用临时回环 PAC，没有写入 Windows 代理。
- 只读检查现有规则，并在内存中模拟保留和退出旧内核，ChatGPT 网页与 API 均命中 VPN 代理。Cursor 和 Grok 仍有无法确定的规则。未停用旧托盘、未打开 GUI 或启用系统接入，未用真实 ISP 认证访问 OpenAI。
- GUI 构建通过 264 项常规测试和 2 项单独运行的环境测试，基础构建通过 143 项测试，两者均通过严格 Clippy。独立构建 `Single-VPN/Mihomo-Dock.exe` 共 6,769,664 字节，SHA-256 为 `b2694414844d51deaa671e34a6f478c9fc870ba5092fcfee15c66cddbf152f8f`。

## 保留旧配置、迁移到单个 VPN 内核（2026-12-19）

- 先复现旧 YAML 把前置 VPN 误当成自身上游。修复后，即使旧入口因配置和环境变量得到更高评分，Windows 正在使用的代理与唯一控制器同进程时，Dock 能跟随该入口。残留的转发声明仅在目标与已确认的新入口一致、控制器不同的情况下跳过。控制器缺失、入口协议不符或仍指向已停用端口时，测试中的 ISP 连接均受阻。
- 实机只读获取两层规则，在内存中将 Windows 入口改为 VPN，并分别保留和移除旧进程记录。两种情况下 `chatgpt.com` 与 `api.openai.com` 都命中 VPN 代理。WinHTTP 对两套回环 PAC 求值，AI、下载、普通站点和原绕过规则均符合预期。
- 另用与 WMSXWD 随附文件哈希相同的内核副本、临时回环端口和虚构凭据验收。Dock 使用隔离内核的实际规则及连接表，经过模拟 HTTP 节点、SOCKS5 ISP 握手，为以上两个域名完成测试数据往返。未授权时和关闭测试内核后均拒绝双跳。未访问公网目标，未使用真实 ISP 账号，未在实机停旧服务或启用系统接入。
- GUI 构建通过 254 项测试，另 2 项环境测试单独通过。基础构建通过 143 项测试，两个构建均通过严格 Clippy。独立输出 `Mihomo-Dock-VPN-Ready.exe` 共 6,716,416 字节，SHA-256 为 `b14d5dc0a5ad9d76e412c3b5f34de27a2d462fd3a4fe3f025a778c1b64eb368b`。正式切换和回退见[迁移说明](MIGRATION.md)。

## Dock 继承两层本机分流（2026-12-19）

Windows 系统代理指向旧托盘，旧托盘的前置组选择本机 VPN。只读检查确认 Dock 能将系统入口与前置 VPN 分开，两个监听端口分别与各自控制器同进程。没有修改系统代理、启动 GUI、切换节点或重载任一在用内核。

- 通过 `cargo test --locked --features gui --all-targets` 的 253 项测试、无 GUI 的 143 项测试和两种构建的严格 Clippy。另单独运行两个环境测试，Windows 回环 PAC 求值和本机规则检查均通过。设置 `DOCK_CHECK_PROFILE` 为待核对的本机配置文件路径后，可用 `cargo test --locked --features gui --lib inspect_local_policy -- --ignored --nocapture` 复核。该测试不读取连接表。
- 本机两层规则均将 `chatgpt.com`、`api.openai.com`、`claude.ai`、`gemini.google.com`、`aistudio.google.com` 判为代理。`cursor.com` 和 `grok.com` 在前置 VPN 规则中无法确定，选择 ISP 或住宅时相应请求会受阻。这些结果只适用于测试时的规则和所列域名。
- 回环测试用模拟控制器和代理验证 ChatGPT 选择 ISP、Gemini 选择住宅、明确直连与拒绝的优先级、下载域名和本机默认选择保留原入口。还覆盖了关闭授权、前置选择切至直连、控制器失联、端口进程归属和协议不符。另在临时目录启动 WMSXWD 随附内核的副本，只用回环模拟节点。以域名和 IP 两种形式测试二级地址，均可在发送二级认证前从隔离控制器取得匹配的 TCP 元数据和节点链。
- 图形版 `Mihomo-Dock-VPN-Bridge.exe` 共 6,716,416 字节，SHA-256 为 `7eb944488819c7ec251f6776d77b53e2f5f0448d59b2ea457a48dfbfa97dd789`。与原版共用本机数据目录和单实例机制。

尚未在真实桌面启用本版系统接入，也未用用户凭据、真实 VPN 断线或公网出口进行验证。规则快照会滞后于实际更改，连接表核验只证明本次连接使用了已知代理节点。

## WMSXWD 单内核可行性（2026-12-19）

**内核支持按服务双跳。WMSXWD 2.0.55 的内置合并路径未通过安全验收。** 客户端随附的 Mihomo v1.19.33 可以执行这些规则，但目前测试的合并方式无法同时保留原分流、让不同 AI 选不同出口，并在 VPN 节点缺失时阻断连接。Dock 保留现有接入方式。

### 现网核对

验证前后分别通过已有 Windows 代理为 `chatgpt.com` 和 `api.openai.com` 建立独立 TLS 连接，证书均通过校验。仅在本机内存中核对两个控制器的连接快照。按测试源端口匹配到旧内核选中的 SOCKS5 ISP，并核对该节点的前置策略指向 WMSXWD。每次握手期间，WMSXWD 都出现唯一一条新建、目标为该 ISP 的连接，经过当前 PROXY 组中的 AnyTLS 节点，随测试连接关闭而消失。该方法提供两段路由的关联证据，无法独立认定公网 IP 的运营商属性。未保存连接表、节点地址或凭据。

### 可重复的隔离测试

在已安装该版本 WMSXWD 的 Windows 机器上，使用 Node.js 22 执行 `node tests/wmsxwd-single-core.mjs <WMSXWD控制端口>`。[测试脚本](../tests/wmsxwd-single-core.mjs)只从运行中的无认证回环控制器读取 `/rules`，要求当前规则类型和本地数据文件与该版本匹配。它不会重载客户端或修改系统设置。Node.js 仅用于此项验收。

测试在临时目录中使用客户端随附的内核副本及本地规则数据，按 `-f -` 方式从标准输入加载测试配置。监听仅限回环，关闭 TUN、DNS 服务与地理数据自动更新。按顺序重建 325 条规则，所有真实出口换成本机模拟节点，直连改成拒绝，IP 规则加上 `no-resolve`。每个测试实例仅运行一个内核。测试只添加三条示例规则，覆盖两个服务。

- 新规则即使放在 MATCH 之前，仍会被原有 AI 规则抢先匹配。保留前两条例外并在原 AI 规则之前插入后，ChatGPT 和 OpenAI API 经过模拟 VPN 和需认证的 SOCKS5 ISP，Gemini 经过模拟 VPN 和需认证的 HTTP 住宅代理。详见 [Mihomo 规则顺序](https://wiki.metacubex.one/config/rules/)。
- 对两个不同的模拟 VPN 节点分别启动验证。已测下载域名、Claude、普通 Google 域名和 8443 端口保持原策略。前置代理返回错误时隧道未建立，未观察到直连。移除增量并以原规则启动，ChatGPT 回到原 AI 组。
- 刻意删除 [dialer-proxy](https://wiki.metacubex.one/config/proxies/dialer-proxy/) 后，本地监听器捕获了绕过 VPN 的直连尝试。因此上线前需核对合并后规则顺序、前置节点和实际连接链。

### 客户端实际合并测试

本轮单独测试了安装包中的配置组件。使用无网络能力的 Windows AppContainer、独立数据目录、随包默认设置、两个模拟 VPN 节点和回环订阅。通过组件的启动接口把 `-f -` 配置交给测试接收程序，用随附内核的 `-t` 校验原始输出。随后在隔离内核中重放输出中的规则、出口和分组，替换为本地模拟端点。自动测速组改为手动选择，直连改为拒绝，关闭 TUN 和 DNS 服务，禁止 IP 规则触发解析。测试覆盖 TCP，未使用真实订阅或操作桌面。上面的仓库脚本只复现内核测试。

| 测试路径 | 客户端实际下发和本地连接结果 |
| --- | --- |
| 开启自定义出口 | 323 条内置规则中有 30 条改为 `CUSTOM-EXIT`，包括兜底 `MATCH`。8 个分类组默认指向该出口，原直连规则不变。ChatGPT、Google、流媒体和未分类域名都经过 VPN 和 ISP。手动选其他节点时可能例外。 |
| 同时保存 ISP 与住宅 | 每次只生成一个 `CUSTOM-EXIT-NODE`。切换到 HTTP 住宅后，ChatGPT 和 Google 一起切换。 |
| 只添加远程规则 | 含节点的 YAML 可以预览。实际没有导入其中的节点、策略组和内联节点提供者。引用未知出口的规则被过滤。引用现有出口的规则排在用户直连例外之前，同域名冲突时会覆盖例外。 |
| 节点订阅与规则订阅分别合并 | 两个节点和三条规则均出现，但 SOCKS5 和 HTTP 节点都丢失了 `dialer-proxy`。本地监听器捕获到 ChatGPT 和 Gemini 绕过 VPN 连接二级代理的尝试。配置语法校验仍通过。 |
| 自定义出口加远程合并 | 用两条 OpenAI 规则和重写后的原规则测试。合并时远程 `MATCH,PROXY` 被丢弃，原兜底仍为 `MATCH,CUSTOM-EXIT`。未分类测试域名仍走 ISP。 |
| 自定义出口加全部替换 | 把 8 个分类的出口统一改为 `PROXY`，保留直连规则，再加两条带端口和下载例外的 OpenAI 规则。ChatGPT 和 API 走双跳，下载、Google、Claude、未分类域名和 8443 走 VPN。此方案接管整张规则表，丢失原分类选择。 |

**失效与恢复。** 在全部替换测试中，已选 VPN 节点返回错误时隧道未建立。若生成配置时 VPN 节点列表为空，客户端会移除出口的前置代理并让 `PROXY` 指向 `DIRECT`。在默认和全部替换两种配置下，监听器都捕获了直连 ISP 的尝试。

重新创建配置组件、读取已保存的出口并选择第二个模拟节点后，规则仍可用。刷新成功后模拟订阅不可用，刷新失败时仍沿用缓存。仅移除远程规则会恢复 `MATCH,CUSTOM-EXIT`，同时关闭自定义出口后才恢复 `MATCH,PROXY` 和原 AI 分组。

未验证完整 GUI 重启、真实订阅更新、TUN 或 UDP。全程未向在用客户端写入订阅或重载配置。测试后再次通过现有系统代理核对 ChatGPT 和 OpenAI API，两条测试连接均匹配到原 VPN 和 ISP。

## Windows 系统接入与分流继承（2026-12-18）

- 使用 `cargo build --locked --release --features gui --bins` 构建。独立文件 `Mihomo-Dock.exe` 与构建产物的 SHA-256 一致，为 `4a71923d9f99b2f9f6728b7d0e16f3936e52e7cd1ca3f58d90180648ee9170df`，共 6,708,224 字节。
- 格式、两种构建的全目标检查和严格 Clippy 通过。无图形界面时通过 143 项测试，启用图形界面时通过 250 项，另有两项依赖环境的测试单独运行并通过。
- 只读检查本机 Mihomo 的运行规则和本地分类数据。系统代理符合接入条件，ChatGPT、OpenAI API、Claude、Gemini、AI Studio、Cursor 与 Grok 的七个测试域名均推断为代理。未请求用户连接表。
- 使用 Windows WinHTTP 在本地执行生成的 PAC，检查 AI、下载、绕过、端口等分支。使用模拟代理验证二跳身份核验与认证阻断，测试控制器失联后不降级为手动选路。恢复辅助进程在隔离目录中随管道关闭正常退出。
- 没有替用户切换 Windows 系统设置，没有修改 VPN 配置。真实桌面接入、异常退出后的系统设置恢复、真实二级代理与公网出口尚待实测。

## 本机代理检测与 AI 分流（2026-12-18 晚）

- 独立目录 `E:\codex-workspaces\mihomo-tray\target-ai\release`，本次图形版构建命令为 `cargo build --locked --release --features gui --bin mihomo-dock`。命令行工具沿用上次构建。
- `mihomo-dock.exe` 共 6,623,744 字节，SHA-256 为 `387796dd2c57361fe33be6e1e36bc9fb6ef6851be28958106b56f7b3c20f7a87`。已核对独立文件 `E:\codex-workspaces\mihomo-tray\Mihomo-Dock.exe` 哈希一致，PE 子系统为 Windows GUI，命令行工具保留 Windows CUI。
- `mihomo-tray.exe` 共 1,593,856 字节，SHA-256 为 `6305b1979db5203b537e108a61eaa9d46e4d4b98cb09ec62c1190d3a6114b511`。
- 格式、两种构建的全目标检查和严格 Clippy 通过。开启 GUI 通过 241 项测试，关闭 GUI 通过 143 项，两个集合包含相同的基础测试。
- 新增代理用户名与密码成对校验。四种协议组合均在模拟代理上分别验证带认证和免认证握手，覆盖本机端口与控制器归属判断。
- 在回环模拟代理上验证 HTTP 和 SOCKS5 首跳、二跳的四种组合，验证双向数据、下载例外、未识别域名、认证失败和首跳缺失。另覆盖双卡表单输入隔离、两种首次保存顺序、已有选择保留、加密读写及损坏检测。
- 使用示例数据离屏检查初次使用、单线路、双线路和深色编辑状态。未操作用户桌面，未用真实账号测试出口、真实 VPN 规则、Edge 运行或常驻内存。

以下各节保留此前诊断版的记录。

## 1. 之前的路由诊断批次与构建

- 规范源码：`E:\Github项目\mihomo-tray`
- 记录时 Git HEAD：`093b8b88dedbc9815b8943758f4493c590cbf32f`
- 构建状态：发布构建成功；此节记录首次提交前的本机检查
- 构建目标目录：`E:\codex-workspaces\mihomo-tray\target-verify`
- 构建命令：

```powershell
$env:CARGO_TARGET_DIR = "E:\codex-workspaces\mihomo-tray\target-verify"
$env:APPDATA = "E:\codex-workspaces\mihomo-tray\test-appdata"
cd E:\Github项目\mihomo-tray
cargo build --locked --release --features gui --bins
```

| 产物 | 大小 | 修改时间（UTC+8） | SHA-256 |
|---|---:|---|---|
| `target-verify\release\mihomo-dock.exe` | 6,389,248 字节 | 2026-12-18 19:28:15 | `674ccf9c1bd386373db8f96ba9b71ea7c840df65d53f2dda182e57bcd429caa6` |
| `target-verify\release\mihomo-tray.exe` | 1,583,616 字节 | 2026-12-18 19:27:50 | `b53a36f03792e905202c3a7a3f4c6c2ff2537f15cac25f9ed7bae6d4a0a385c3` |

这两个产物仅完成构建、大小核对和 SHA-256 记录；CLI 已对表中 `mihomo-tray.exe` 完成无界面冒烟，**GUI 尚未启动**。无界面 CLI 冒烟结果单独记录，不能替代 GUI 验收。旧目录 `E:\codex-workspaces\mihomo-tray\target\release` 中的二进制不属于本批次。

## 2. 已通过的静态与自动化检查

| 检查 | 结果 |
|---|---|
| `cargo fmt --all -- --check` | 通过 |
| `cargo check --locked --all-targets` | 通过 |
| `cargo check --locked --features gui --all-targets` | 通过 |
| `cargo clippy --locked --all-targets -- -D warnings` | 通过 |
| `cargo clippy --locked --features gui --all-targets -- -D warnings` | 通过 |
| `cargo test --locked --features gui --all-targets` | 通过：231 个库测试，0 失败，0 忽略；两个二进制目标均无测试 |
| `cargo test --locked --all-targets` | 通过：143 个库测试，0 失败，0 忽略 |
| `cargo build --locked --release --features gui --bins` | 通过 |
| GitHub Actions 工作流 YAML | 通过离线 `serde_yaml` 解析；当时尚未在 GitHub 运行 |
| `git diff --check` | 通过 |

补充：以上检查已使用 `--locked` 在隔离的 scratch `APPDATA` 下最终复跑；发布构建后重新记录了上表大小、修改时间与 SHA-256，并对新的 `mihomo-tray.exe` 复跑了无界面 CLI 冒烟。最终工作流只安装 GNU Rust、rustfmt、Clippy 和缺失的 MinGW-w64，并覆盖 GUI / 非 GUI 的全目标检查、严格 Clippy、测试和发布构建，不包含额外运行测试或系统状态操作。`.github/workflows/windows-checks.yml` 已纳入当前工作树并完成最终 YAML 复解析；线上验证结果请查看对应提交的 GitHub Actions 记录。本机未安装 actionlint，工作流仅完成 YAML 解析与逐项静态核对。

本批次库测试覆盖的主要确定性行为：

- LocalDefault 通过完整有效规则集的最终 `MATCH` 解析；最终上游必须已加载、启用且非特殊，递归组必须至少包含一个可用成员，运行时模式、规则与地址族关联也必须可确认。
- LocalDefault 的代理监听器与已认证控制器监听器必须证明属于同一个非零 PID；任一对应端点存在多个不同 PID、缺少证据或地址族不匹配时均拒绝建立关联。
- ISP / 住宅名称仅作提示；递归检查已加载、启用、非特殊出站及可用组成员，并限制循环与递归深度。
- 等价 IPv6 拼写在按端口匹配前规范化；通配监听只匹配同地址族的具体地址，控制器排除同时核对地址与地址族，不再仅凭端口移除候选。
- 顶层与命名监听器的声明协议贯穿发现、复制、托盘和 CLI；观察到的 TCP 监听本身不证明 HTTP，未知或冲突协议会阻止复制而不是静默按 HTTP 输出。
- `allow-lan`、`bind-address`、通配监听地址与 `localhost` 的地址族匹配和本地探测归一化。
- VPN 强制限制提示不会被普通警告挤出，路由展示保留 IPv4 前缀。
- `/traffic` 首个 NDJSON 对象提供汇总计数；缺失字段保持未知，不等待无限数据流结束。
- 默认轮询不请求 `/connections`；明确同意后才采集连接明细、活跃连接数和核心内存。
- 启用 AccessKit 的无界面 egui 回归通过合成点击撤销敏感授权，验证同一绘制帧及无障碍树同时隐藏已保留的敏感行和连接汇总，后续帧保持干净；生产区域仍默认折叠。
- 在 `/connections` 请求开始前撤销同意会跳过请求；请求在途时撤销会丢弃响应。已发出请求无法撤回，但响应不会发布或显示。
- worker 发布更新前及应用接收快照时均有隐私兜底；撤销后清除已保留明细，流量汇总保留。
- 规则预览保持纯计算和未应用边界；导出使用新建文件，不覆盖已有文件。

## 3. 无界面发布冒烟（已通过）

子智能体在 `E:\codex-workspaces\mihomo-tray\headless-current\` 中搭建仅绑定 `127.0.0.1` 的 scratch mock，未访问真实控制器。完整证据见 `headless-current\headless-report.md`。

| 检查 | 结果 |
|---|---|
| 发布 CLI `--help` | 通过；退出码 0，stderr 为空 |
| `api /traffic` | 通过；仅首个 NDJSON 对象，服务端保持响应打开时约 30.66 ms 返回 |
| `nodes` | 通过；退出码 0，输出与假代理组一致 |
| `snapshot` | 通过；退出码 0，输出与假快照一致；该命令按设计直接请求 `/connections` |

mock 使用动态端口 `53333`，只接收来自 `127.0.0.1` 的请求；没有访问外网、`D:\mihomo` 或真实 Mihomo 控制器，也没有启动 `mihomo-dock.exe`。测试后 mock PID `37892` 已退出，端口复测为无监听，无后台进程遗留。

## 4. 尚未完成的 GUI 运行验收

以下项目必须在隔离的 scratch `APPDATA` 和本地 mock 控制器环境中，由用户手动操作或获得新的桌面自动化授权后执行：

- [ ] 从托盘进入路由页，验证概览、上游、规则、预览、当前规则、监听器、采样连接和 VPN 区域的顺序。
- [ ] 创建、删除和排序预设 / 自定义域名草稿，选择目标并启用规则，检查纯 YAML 预览。
- [ ] 确认没有应用、重载、节点切换或关闭连接控件。
- [ ] 验证复制与新建文件导出；已有文件不得被覆盖。
- [ ] 保存草稿后确认只写入 scratch 设置文件的 `overlay` 字段。
- [ ] 验证未加载、禁用或无法解析的 ISP / 住宅上游不可选，目标名称不构成出口保证。
- [ ] 验证默认只请求 `/traffic`，不请求 `/connections`，活跃连接数和核心内存显示未知。
- [ ] 明确同意后验证 `/connections` 采集和最多 20 条样本；撤销当帧同时隐藏敏感样本与连接汇总，后续轮询停止请求并清除已保留明细。
- [ ] 验证仅当所选代理与已认证控制器监听器可证明属于同一个非零 PID 时才关联 LocalDefault；缺失证据或多 PID 歧义时拒绝关联。
- [ ] 验证声明协议显示与复制一致；协议未知或冲突时拒绝复制，不静默生成 HTTP 地址。
- [ ] 点击“检查 VPN / 分流”后验证后台查询、IPv4 路由前缀及覆盖限制提示。
- [ ] 验证 `720 × 720` 路由页滚动、键盘可达性、浅色 / 深色和高对比度显示。
- [ ] 测量当前发布构建隐藏后的工作集、私有工作集与 Private Bytes，确认是否达到 < 60 MiB 工作集目标。

当前发布构建的 GUI 未启动，因此上述项目全部保持待验收；本批次也没有执行实时 VPN 查询。内存调研确认现有隐藏路径不会可靠回收 eframe / glow 渲染模块，空窗口基线也已超过 60 MiB；独立 renderer-helper 只有 scratch 原型源码，尚未构建或测量，不能作为已达标结论。

## 5. 历史运行验收的适用范围

`E:\codex-workspaces\mihomo-tray\acceptance-current\acceptance-report.md` 记录的是旧版构建：

- 大小 6,092,800 字节；
- SHA-256 `8902C0E5EC4676A28B4493F2BA28758B67F77F1037BB497FDF661CF467258AEE`；
- 当时 122 个库测试通过；
- 原生托盘、面板、设置、主题、后台刷新、单实例唤醒和退出等运行验收通过；
- 隐藏工作集 82.832–87.355 MiB，未达到 < 60 MiB 目标。

该结果早于路由 / VPN 正确性修复和连接隐私重构，不能作为当前发布构建的运行或内存验收结论。

## 6. 安全与未操作项

本批次的源码与构建检查没有启动 `mihomo-dock.exe`、操作桌面或执行实时 VPN 查询；没有修改 `D:\mihomo`、系统代理、TUN、自动启动注册表或 Mihomo 核心状态；没有写入真实 `%APPDATA%\MihomoDock`。已在本机核对原配置和相关服务状态，未将系统快照和配置文件指纹纳入仓库。
