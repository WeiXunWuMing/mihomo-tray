# Mihomo Dock

日常只需 **一个 Mihomo Dock 托盘 + 你常用的 VPN**。VPN 继续管理节点、订阅和基础分流。Dock 给指定的 AI 服务追加 ISP 或住宅代理，不启动第二个 VPN 内核，不要求安装旧托盘或导入订阅。

| VPN 提供的能力 | Dock 可以做什么 |
| --- | --- |
| 本机代理和可关联的 Mihomo 控制器 | 读取规则和节点，按 VPN 的代理判定追加第二跳。支持系统接入、独立窗口和应用入口 |
| 仅提供本机 HTTP 或 SOCKS5 代理 | 支持符合下方条件的系统接入、独立窗口和应用入口。不能核验 VPN 内部的分流和实际节点 |
| 只有隧道或虚拟网卡，没有本机代理端口 | 暂不支持。若客户端允许，可先开启本机 HTTP 或 SOCKS5 入口 |

## 开始使用 AI 分流

**旧托盘还在运行时**，请先看[试用说明](docs/使用说明.txt)。配置 ISP 并允许核验后，依次点「试用单 VPN」「测 ChatGPT」「打开试用窗口」。这样可保留现有网络，单独验证前置 VPN 和 ISP。试用期间无需开启「系统接入」。

1. 开启 VPN 的本机代理，点「重新检测」。自动识别不到时，点「指定入口」。若显示「填入 Windows 代理」，点击即可填入本机 HTTP 端口。也可选择 HTTP 或 SOCKS5，填写 VPN 在 `127.0.0.1` 上的端口，核对进程名再确认。只支持无需认证的本机入口。手动指定仅本次运行有效，端口换了进程会暂停分流。首次打开两张卡片均为空，开机启动默认关闭。
2. 在 ISP 或住宅代理卡片选择协议，填写代理地址和端口。需要认证时再填写服务商提供的代理用户名和密码，免认证时两项都留空。「测延迟」通过本机代理尝试建立到 `api.openai.com:443` 的隧道。只有点「保存」才会写入代理配置。
3. 先保存的线路成为全部 21 个 AI 服务的默认值。再添加另一条不会覆盖已有选择。例如先保存 ISP，再保存住宅，然后在 Google Gemini / AI Studio 一行点「住宅」。服务选择立即保存，对新连接生效。可以随时选回「本机代理」跳过第二跳。升级后新增服务沿用已保存的默认线路。
4. 常规使用时，可点「系统接入」再「确认开启」，也可点「打开分流窗口」使用独立 Edge，或把「复制入口」得到的 `http://127.0.0.1:17893` 填入应用的 **HTTPS 代理**。独立窗口使用自己的浏览器资料，退出工具或移除最后一条代理后，请取消应用内的代理设置。
5. 底部只在内存中保留对应入口最近一条 AI 隧道的线路、耗时和结果。核验成功时优先显示本次连接的实际节点名，部分看起来像凭据、地址或过长的名字会省略。取消授权会清空记录并关闭试用。已启用的系统接入保持开启，需要核验的双跳将暂停，避免绕开指定线路。可手动关闭系统接入。失败时悬停查看原因。没有周期性访问 AI 站点。

从旧托盘迁移时，先点「迁移检查」查看仍在使用 `7891` 的进程。检查本身不改网络。选择「确认检测并接入」后，Dock 在临时启用 Windows 自动代理脚本前后各核验一次 ChatGPT 网页与 API 隧道，复核失败会撤回本次接入。只有独立 VPN 已就绪、旧端口空闲时才可勾选兼容入口。详见[独立试用与迁移](docs/MIGRATION.md)。

### Windows 系统接入

默认关闭。点「系统接入」先检查 Windows 当前设置，确认范围后才临时启用 PAC。普通 VPN 需要本机 IPv4 代理，开启时和连接时都会检查监听进程。若端口被其他进程接管，新连接暂停。关闭接入后重新检测并确认入口即可。手动指定的入口也要重新确认。

| 开启前的 Windows 设置 | AI 的 HTTPS 请求 | 其他网站和已排除下载 |
| --- | --- | --- |
| 已启用单一 HTTP 手动代理，地址与 VPN 入口一致 | 经 Dock 到该 HTTP 入口，按所选服务决定第二跳 | 原 HTTP 代理，保留简单绕过项 |
| 仅启用直接连接，无手动代理、自动发现或自动脚本 | 经 Dock 到选定的 HTTP 或 SOCKS5 入口，按所选服务决定第二跳 | 维持不使用系统代理，由原路由表或 VPN 的 TUN 处理 |

如果已配置其他 PAC、只有自动发现、使用复杂绕过表达式、按协议分别设置代理或入口不匹配，保留 Windows 设置。此时可用独立窗口或应用入口。未启用的手动代理与其绕过清单不会激活。

Dock 通过 [WinINet 连接选项](https://learn.microsoft.com/en-us/windows/win32/api/wininet/ns-wininet-internet_per_conn_optionw)临时启用本机 PAC 自动配置脚本，使用手动代理时临时暂停 WPAD 自动检测。手动代理地址及原绕过清单保持原值。脚本按已有简单绕过项处理，预设 AI 域名的 HTTPS / WSS 连接交给 Dock，其余地址及已列出的下载域名沿用表中的原路径。为适应 [WinHTTP 按主机缓存代理结果](https://learn.microsoft.com/en-us/windows/win32/api/winhttp/ns-winhttp-winhttp_autoproxy_options)的行为，Dock 收到 CONNECT 后才检查端口。仅 443 可追加第二跳，其他端口按原目标交回 VPN。脚本不含 ISP 或住宅代理凭据。已打开的长连接和缓存的代理设置可能需要重建连接才会刷新。

VPN 暂时离线时，只要系统入口设置未变且分流服务仍在运行，已接入的 AI 请求会继续送到 Dock，无法建立所选双跳时会失败。关闭系统接入、移除最后一条代理、发现 Windows 改用了其他代理设置或退出程序时，Dock 只撤回仍由它持有的脚本。关闭窗口到托盘不会退出。接入期间，同一 EXE 的恢复进程等待主进程退出，主进程异常结束时尝试还原。若系统断电导致两者同时结束，下次启动还会核对恢复记录。遇到系统策略阻止恢复时，可在 Windows「网络和 Internet → 代理」中核对本机脚本地址，手动关闭对应的 Dock 脚本。

范围限于[支持系统 PAC 的应用](https://chromium.googlesource.com/chromium/src/+/HEAD/net/docs/proxy.md)。自带代理、忽略系统设置、UDP 或脚本加载失败都可能绕过 Dock。脚本给 AI 域名只返回一个入口，没有追加直连备用项。系统接入无法强制所有应用都使用该入口。

### TUN 和分流规则分别控制什么

- VPN 的 [TUN 虚拟网卡](https://wiki.metacubex.one/config/inbound/tun/)可通过自动路由接收系统流量。它本身无法保证流量进入 Dock 或通过 ISP。Dock 不修改 TUN、DNS 或路由表。在「运行概览」查看主内核和前置 VPN 分别上报的状态。未上报时显示未知。
- 首页「分流设置」显示本次使用的 VPN 模式、TUN 状态和启用的规则数。规则模式从上到下判断，全局模式看 GLOBAL 组，直连模式暂停双跳。悬停服务名可查看各域名的判定。诊断页中的 YAML 草稿不会改变运行规则。
- 普通 VPN 缺少可读控制器时，Dock 直接按 AI 服务选择请求对应的二级地址。此时无法预判 VPN 是否会将 AI 域名直连，也无法证明二级地址确实经过 VPN 节点。请核对 VPN 自己的选路，特别是 ISP 或住宅代理地址。

### 哪些流量会经过第二跳

- 例如 ChatGPT 可走「本机 VPN 代理 → ISP → ChatGPT」。本工具只拨本机代理，识别到本机对二级代理指定直连或拒绝时会停止连接。首跳缺失或二级认证失败时不会自行改用直连。
- 关联 Mihomo 后，读取运行时 [规则和代理组](https://wiki.metacubex.one/api/)，按[原顺序](https://wiki.metacubex.one/config/rules/)判断，跳过已禁用规则。诊断列表只显示前 100 条，匹配器使用完整快照。选择 ISP 或住宅时，只给判定为代理的目标加第二跳，明确直连的目标交给作出直连决定的内核，拒绝或无法判定的目标暂停连接。「部分待判定」只影响无法判定的域名，悬停服务名查看详情。也可手动选择「本机代理」沿用原线路。
- 支持域名、关键词、目的端口与入站端口（单端口、列表及闭区间，如 `80/443/8000-8080`，最多 28 段）、TCP、默认入站名称、Dock 自身进程名、IP 网段、常见代理组当前选择和 MATCH。空段、倒序区间或超出 65535 的端口保守标为未判定。IP 规则的 no-resolve 以同一控制器、相同数量和对应位置的本地配置为依据。会读取配置同目录下最多 16 MiB 的 geosite.dat，核对分类、位置及控制器记录数，在内存中保留最多 16,384 条分类匹配项。若前面的 IP 网段需要 DNS，只有所有可能命中结果都和后面的明确命中结果一致时才采用该判断。无法复现的正则、外部 RULE-SET 或缺少上下文会停止推断。文件和运行内核仍可能有差异。经过 Dock 时 Mihomo 看到的进程是 Dock，原应用的进程分流可能改变。
- 二级代理地址单独检查。遇到明确直连或拒绝会阻断。存在两层本机代理或二级地址选路不明时，需要勾选「允许读连接表核验双跳」。授权后，每次双跳会从实际前置内核读取 `/connections`，核对本次 TCP 源地址和端口、入站端口、目标及节点。该接口返回全局连接快照，核验过程不保存记录。缺乏唯一证据或核验超时会在发出二级代理认证前停止。授权仅本次运行有效，检测到核验控制器或进程变更后需重新授权，与诊断页的采样授权独立。
- 非 AI 域名和[已列出的下载域名](src/presets.rs)在系统接入时保持原有路径，在显式应用入口时交给本机 VPN。不会解密 HTTPS，因此同一域名下无法按路径区分下载和对话。[OpenAI 文件上传](https://help.openai.com/en/articles/9247338-network-recommendations-for-chatgpt-errors-on-web-and-apps)使用的 `files.oaiusercontent.com` 保留在 OpenAI 规则内。悬停服务名可查看覆盖域名。
- 分流配置单独用 Windows DPAPI 加密写入 `%APPDATA%\MihomoDock\ai-routes.dat`。HTTP Basic 和 SOCKS5 用户名密码认证自身不提供传输加密，请使用可信链路。本机入口仅监听回环地址，本机其他进程也可使用。
- 「高级与诊断」中的 YAML 草稿独立保存，不改变当前分流，也不包含代理凭据。

### 部分域名待判定时

默认保持 VPN 的规则顺序。如果某些服务仍显示「待判定」，先保存 ISP 或住宅代理，勾选「允许读连接表核验双跳」，再从「分流设置」打开「增强分流 · 仅本次运行」。在迁移期间，请在「试用单 VPN」之前打开。服务旁的「增强」数字表示可用增强规则处理的预设域名数量。实际请求仍要通过节点核验。

1. Dock 只读核对本机 Mihomo 的规则集。域名明确要求直连时交回 VPN，拒绝时拦截。规则集缺失、过期、无法解析、可能命中 IP 拒绝规则时均暂停相应双跳。
2. 对选了二跳的预设 AI 域名，仅处理 HTTPS CONNECT 443。若只剩 IP 直连的不确定性，且后续明确命中代理，允许按域名优先。**这可能使原本按目标 IP 直连的请求走二跳**。不会为了判定而在本机解析目标域名。已列出的 19 个下载域名保留原线路，`oaistatsig.com` 不享受增强例外。
3. 增强模式不会放宽对 ISP 或住宅代理地址的检查。每次双跳须先核对实际 VPN 节点，核验的是到二级代理的连接。仅凭这项核验无法确认最终网站可用或出口 IP。关闭增强后，新连接立即恢复原判定，已建立的常规隧道可继续使用。撤回授权或退出会清除开关。

只在开启增强后读取本地控制器的 `/providers/rules`。WMSXWD 按控制器进程识别其数据目录。其他可识别的 Mihomo 客户端需要本机配置明确声明同目录的同名 `file` 规则集。按顺序检查前 8 条 RULE-SET 引用，比对名称、类型、条数和修改时间。仅支持 [MRS v1](https://github.com/MetaCubeX/mihomo/blob/v1.19.33/rules/provider/mrs_reader.go) 的 [Domain](https://github.com/MetaCubeX/mihomo/blob/v1.19.33/component/trie/domain_set.go) 与 [IPCIDR](https://github.com/MetaCubeX/mihomo/blob/v1.19.33/component/cidr/ipcidr_set_bin.go)，单文件最多 4 MiB，解压后最多 8 MiB。文件元数据一致仍无法保证与内核内存中的内容完全相同。遇到无法确定的单标签通配分支时停止推断。

### 仅迁移时使用旧托盘

若 Windows 代理指向旧托盘，而旧托盘配置中的 `dialer-proxy` 直接或通过一层选择组指向另一个本机 Mihomo，Dock 会按已声明的回环 IP、端口、协议、当前组选择和进程归属识别 VPN。两端都须有可读取的控制器。存在多个候选、实际选择不符或前置内核不可用时，暂停依赖该前置的双跳。不会改写 WMSXWD 配置或安装规则订阅。

| 在 Dock 中选择 | 本机代理接到的连接目标 | 后续处理 |
|---|---|---|
| 本机代理、已列明的下载域名、未匹配服务 | 原站域名 | 沿用本机规则，原有的 ISP 链路仍可能生效 |
| ISP 或住宅代理 | 先检查原入口与前置 VPN 的目标规则，再通过已识别的 VPN 连接二级地址 | 在核验通过的隧道内向二级代理请求原站 |

例如 Windows 入口是 `7891`、VPN 是 `7890`。选择「本机代理」时仍交给 `7891`，原有的 ISP 规则可能继续生效。改选「住宅」时，只有满足两层分流条件的 AI 连接才通过 `7890` 建立到住宅代理的隧道。端口来自自动检测。原入口与 VPN 的规则均按周期快照判断，核验覆盖实际连接到二级地址的节点，不会额外访问目标网站试探规则。

「试用单 VPN」另开一个随机本机端口。试用流量只看已确认的前置 VPN 规则，常规入口继续按上表工作。点「打开试用窗口」会启动独立的 Edge InPrivate 窗口，普通 HTTP 交给前置 VPN，HTTPS 交给临时端口。试用不会修改 Windows 代理设置。请先关闭试用窗口，再结束试用。

准备停用旧托盘时，请先[验证新入口并准备回退](docs/MIGRATION.md)。当 Windows 已使用前置 VPN 的端口，且该端口与唯一可用控制器同进程，Dock 优先跟随它。保留旧 YAML 不会让前置 VPN 重复连接自身。固定使用旧端口的应用仍需单独迁移。

### 基础规则如何维护

建议由一个主内核维护基础规则。保留入口、防回环、拒绝和局域网规则，给二级代理地址指定前置 VPN 节点。Dock 保存各 AI 服务的出口偏好。不要在两个客户端里再各装一套完整模板。若下游 VPN 客户端也启用了分流，仍需确认它怎样处理二级代理地址。

- [MetaCubeX AI 分类](https://github.com/MetaCubeX/meta-rules-dat/blob/meta/geo/geosite/category-ai-%21cn.list) 和 v2fly 的 [Windsurf](https://github.com/v2fly/domain-list-community/blob/master/data/windsurf)、[JetBrains AI](https://github.com/v2fly/domain-list-community/blob/master/data/jetbrains-ai)、[ElevenLabs](https://github.com/v2fly/domain-list-community/blob/master/data/elevenlabs) 用于核对服务专用域名。预设保留独立的下载例外，未纳入通用登录、支付或整段共享 CDN。
- [Loyalsoldier/clash-rules](https://github.com/Loyalsoldier/clash-rules) 可按需选用 private、direct、proxy 等独立集合。
- [blackmatrix7 OpenAI 清单](https://github.com/blackmatrix7/ios_rule_script/blob/master/rule/Clash/OpenAI/OpenAI.list) 可用于人工检查服务域名。要单独核对下载、静态资源、登录及共用 CDN。

公共规则会变化。建议只引用需要的[规则集合](https://wiki.metacubex.one/config/rule-providers/)，固定核对过的版本，审阅差异后再更新，保留可回退副本。Dock 不自动下载或安装外部规则。

项目目录：`E:\Github项目\mihomo-tray`

构建输出目录：`E:\codex-workspaces\mihomo-tray\target`（本机使用独立 ASCII 路径）
产品代号：**Mihomo Dock**（延续 `mihomo-tray` 工程名）

## 目标

保留原有 VPN 客户端和用户的分流策略，在 Rust 托盘应用中完成 AI 二级代理配置和按服务选路。

- 不依赖 Python / PowerShell 运行时
- 自动发现系统代理、代理端口、Mihomo 控制器和节点
- 在同一窗口完成出口配置、分流和连接诊断
- 所有可能影响系统网络的操作都有备份、确认和回滚
- 默认只观察，不擅自接管其他客户端

## 当前进度

- [x] Rust 工具链与 MinGW-w64 环境
- [x] 自动读取 Windows 系统代理，手动确认后启用本机 PAC
- [x] 原生扫描 IPv4 / IPv6 监听端口与进程
- [x] 识别 Mihomo / Clash / sing-box / v2ray / wmsxwd 等进程
- [x] 从 YAML 配置读取代理端口、控制器和 API secret
- [x] GUI 默认调用 Mihomo `/version`、`/configs`、`/proxies`、`/rules`、`/traffic`，其中 `/traffic` 仅读取首个 NDJSON 对象；GUI 仅在明确同意后额外读取 `/connections`。CLI `snapshot` 会直接请求 `/connections`，显式 `api /connections` 也会直接读取，均不受 GUI 会话授权控制
- [x] 代理组、当前节点和节点数量一览
- [x] 路由、监听地址、规则去向与上游可用性只读清单
- [x] 按应用接入的 AI 分流、双代理配置、隧道延迟与最近一次连接状态
- [x] 高级页 AI 服务预设与自定义域名规则草稿、纯 YAML 预览、复制和新建文件导出
- [x] 按需后台查询 Windows VPN / 分流可见性，并明确展示覆盖限制
- [x] 持续监测端口、控制器和系统代理变化
- [x] `detect`、`doctor`、`nodes`、`watch`、`snapshot`、`api` 诊断命令
- [x] 原生托盘、紧凑面板、设置页、路由页、单实例唤醒与关闭到托盘
- [x] 主题：浅色 / 深色 / 跟随系统；实时流量曲线与数据表
- [ ] 完成本机托盘、设置、路由页、后台刷新与内存验收
- [ ] 独立 TUN 管理与跨模式切换
- [ ] 节点管理、测速、流量与连接管理
- [ ] 订阅、多内核与自动守护
- [x] 当前用户开机启动（显式开启，不覆盖其他程序的启动项）
- [ ] 安装包、签名与自动更新

> 当前 GUI 仅在确认系统接入后临时启用自动脚本。TUN 状态只读。

## 构建

需要 Windows、Rust stable（项目声明 `rust-version = "1.95"`）和 MinGW-w64（GNU 工具链）。

本机规范项目路径包含中文。GNU 链接器在该路径下可能失败，因此使用独立 ASCII 构建目录：

```powershell
$env:PATH = "C:\Users\Administrator\.cargo\bin;C:\tools\winlibs-mingw64\mingw64\bin;$env:PATH"
$env:CARGO_TARGET_DIR = "E:\codex-workspaces\mihomo-tray\target"

cd E:\Github项目\mihomo-tray
cargo fmt --all
cargo check --features gui --all-targets
cargo clippy --features gui --all-targets -- -D warnings
cargo test --features gui --all-targets
cargo test --all-targets
cargo build --release --features gui --bin mihomo-dock
```

只构建 CLI 时不需要 `--features gui`：

```powershell
cargo build --release
```

### 持续检查

GitHub Actions 的 `Windows checks` 工作流在 Windows 上安装 GNU Rust 工具链与 MinGW-w64，使用 `--locked` 执行格式检查、GUI / 非 GUI 全目标检查与测试、严格 Clippy 和发布构建。它只运行编译及纯函数 / 本地 mock 测试，不连接真实 Mihomo 控制器，也不操作桌面、系统代理、TUN 或自动启动状态。

## 使用

### 原生托盘

```powershell
# 按已保存设置启动，首次启动显示 AI 分流
E:\codex-workspaces\mihomo-tray\target\release\mihomo-dock.exe

# 仅本次新主实例强制隐藏到托盘（不会改写设置）
E:\codex-workspaces\mihomo-tray\target\release\mihomo-dock.exe --minimized
```

- 左键托盘图标隐藏窗口或打开 AI 分流，右键打开原生菜单。
- `--minimized` 只影响本次启动的主实例，不会改变正在运行实例的窗口状态。
- 正常运行期间再次启动 `mihomo-dock.exe` 会唤醒已有实例，然后新进程退出。
- 若已有实例正在退出，新进程最多等待 5 秒；旧实例完成退出后，新进程成为主实例并保留本次启动的窗口显示请求。超过 5 秒仍未完成退出时，新进程报错退出。
- 默认关闭窗口只隐藏到托盘；从托盘菜单选择“退出”才会结束程序。
- 按 `Esc` 从设置回到运行概览，从运行概览或高级页回到 AI 分流，在 AI 分流页按下则隐藏窗口。
- 设置保存在 `%APPDATA%\MihomoDock\settings.json`；规则草稿也保存在该文件的 `overlay` 字段中。
- 开机启动注册在 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\MihomoDock`；只在用户明确开启时写入，命令为 `"<exe>" --minimized`。

### 路由与上游

从「AI 分流」打开「高级与诊断」，可查看以下信息。

- 当前模式、规则来源、有效规则统计、代理 / 直连 / 拒绝规则数量与解析限制；
- 本机默认代理、ISP 和住宅代理的已加载 / 可用状态；本机默认代理还要求代理监听与已认证控制器监听由同一个非零 PID 持有；
- 有效规则列表与配置声明的监听地址；
- 默认折叠的采样连接路由，以及按需查询的 Windows VPN / 分流清单。

规则草稿支持 21 个静态 AI 服务预设和自定义纯域名。新规则默认禁用。每条规则选择本机默认代理、ISP 或住宅代理。只有运行时已加载且可解析到可用成员的上游才可选择。未加载、禁用、特殊出站、循环组和不可用组不会被当作可用上游。

本机默认代理还要求监听表证明选中代理与提供运行时清单的已认证控制器监听属于同一个非零 PID；缺失或多义证据时不会提供该选项。监听链路先比较规范化 IP，等价 IPv6 写法可以匹配，通配地址只作用于同地址族。控制器排除也保留地址族，不会仅因端口相同就删除另一族中的有效代理。

“复制代理地址”会保留已确认的 HTTP / HTTPS / SOCKS5 协议。命名监听协议来自配置声明，系统代理与环境变量也需有明确协议；仅 TCP 可连接不代表 HTTP，协议未知或证据冲突时拒绝复制。

“未应用的规则预览”只生成 `DOMAIN-SUFFIX` YAML 序列，不添加顶层 `rules:` 键或最终 `MATCH`。可复制文本或通过文件对话框导出到新文件；导出不会覆盖已有文件，也不会写入 Mihomo 配置、重载核心或修改系统代理 / TUN。

规则页没有应用或重载按钮。ISP / 住宅名称只是分类提示，不代表已验证的出口身份、健康状态或线路类型。Mihomo 规则也无法接管绕过 Mihomo 的流量。

Windows VPN 查询只在点击“检查 VPN / 分流”后在后台执行；当前仅枚举 IPv4 接口、各接口的 IPv4 地址数量和路由，不查询 Windows 内置 VPN 连接名称，也不能完整覆盖第三方 VPN、IPv6 或应用级分流。空列表不等于没有 VPN。

### 只读诊断 CLI

```powershell
$cli = "E:\codex-workspaces\mihomo-tray\target\release\mihomo-tray.exe"

# 自动发现当前机器的代理端口、控制器和进程
& $cli detect --config D:\mihomo\config.yaml

# 诊断配置、控制器、代理端口和系统代理是否一致
& $cli doctor --config D:\mihomo\config.yaml

# 输出控制器、节点组和连接快照；snapshot 直接请求 /connections，可能输出敏感连接信息
& $cli snapshot --config D:\mihomo\config.yaml --json

# 查看代理组、当前节点和节点数量
& $cli nodes --config D:\mihomo\config.yaml

# 持续监测端口、控制器和系统代理变化
& $cli watch --config D:\mihomo\config.yaml --interval 5

# 调用只读 API；`/traffic` 只读取首个 NDJSON JSON 对象后退出
& $cli api --config D:\mihomo\config.yaml /proxies
```

GUI 读取 `/traffic` 返回的首个累计计数器后关闭响应，按采样间隔差分计算上下行速率，不等待无限 NDJSON 数据流结束。首次基线、计数器重置、部分字段缺失或控制器读取失败时显示“未知”，不会把缺失数据当成零。

采样连接明细可能包含目标域名、目的地、进程名、代理链和规则。GUI 默认不请求 `/connections`。只有明确勾选「采样连接路由」后，诊断页才会定期读取连接并保留最多 20 条样本及汇总。首页的「允许读连接表核验双跳」单独授权，授权后逐条核验双跳连接，不填充诊断页。两种授权都不写入设置，重启后默认关闭。取消诊断授权时，界面隐藏明细，后台清除样本。已发出的请求无法撤回，在途响应会被丢弃。

- 点击“刷新”可立即重新发现并读取控制器；重复请求会合并，旧结果不会覆盖较新的手动刷新。
- 设置文件被其他程序修改后，后台会同步已保存的监控设置；界面中尚未保存的修改会保留，并显示同步提示。
- 某个 API 端点失败时，界面保留其他成功数据并显示部分不可用警告；只有全部端点失败才显示控制器整体错误。

## 文档

- [产品设计](docs/PRODUCT.md)
- [功能与设置清单](docs/FEATURES.md)
- [界面设计规范](docs/DESIGN.md)
- [界面设计与未来线框](docs/UI.md)
- [界面原型](docs/ui-mockup.html)
- [技术架构](docs/ARCHITECTURE.md)
- [当前验收记录](docs/ACCEPTANCE.md)
- [现有脚本迁移方案](docs/MIGRATION.md)
- [实施路线](docs/ROADMAP.md)

## 安全说明

- API secret 只从配置读取到内存，不写入日志。
- 诊断 JSON 不输出 secret。
- 自动发现阶段只做本地 TCP 连接和本地控制器 API 请求。
- 系统接入须用户确认，退出时只撤回本程序仍持有的 PAC。Dock 不修改 Mihomo 配置、重载核心、切换节点或修改 TUN。
- 「测延迟」和试用中的「测 ChatGPT」会按需发起代理隧道测试，不定时访问 AI 网站。
- 规则草稿与 YAML 导出是未应用的规划产物，不是实时生效的配置。
- 按需 VPN 查询只调用 Windows IP Helper 的只读接口；不读取凭据、不执行 PAC、不修改路由，也不要求默认提权。
