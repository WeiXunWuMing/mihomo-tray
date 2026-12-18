# 技术架构

> 第 1 节记录当前单 crate 实现。发现与轮询使用专用线程，AI 入口和手动检测按需启动 Tokio。第 2–10 节描述完整产品目标。

## 1. 技术选型

| 层 | 选型 | 理由 |
|---|---|---|
| 语言 | Rust | 原生、低内存、易测试、单文件发布 |
| 托盘 | `tray-icon` | 原生 Windows 托盘，无 WebView |
| GUI | `eframe` / `egui` | 纯 Rust、跨平台、二进制体积可控 |
| Windows API | `windows-sys` / `winreg` | 注册表、端口、进程、TUN 辅助 |
| HTTP | `reqwest` blocking client | 当前由后台 worker 调用 Mihomo REST API，不阻塞 UI |
| 配置 | `serde_yaml` / `serde_json` | YAML 配置与 JSON 设置 |
| 异步 | 专用线程 + `std::sync::mpsc`、Tokio | 独立轮询线程，分流使用一个 Tokio 工作线程 |
| 存储 | JSON 设置文件、Windows DPAPI | ISP、住宅代理参数和分流选择加密后单独存储 |
| 日志 | 启动错误输出到 stderr | 图形版以 Windows GUI 子系统发布，手动正常打开失败时显示错误对话框，无文件日志 |
| 安装 | MSI / ZIP + 签名 | 后续目标；当前只提供 release 可执行文件 |

当前版本是单 crate 模块化结构，尚未拆分为 workspace。

### 当前 v0.1 实现边界

- GUI 入口为 `mihomo-dock`，CLI 入口为 `mihomo-tray`；CLI 构建不依赖 GUI。
- 启动时先通过 Windows 命名 mutex / event 获取单实例所有权，再由主实例读取 `%APPDATA%\MihomoDock\settings.json`。
- `tray-icon` 提供原生托盘和菜单；`eframe` 提供紧凑面板、设置视图与 `720 × 720` 路由视图。
- 本机发现与控制器请求在专用 `mihomo-poll-worker` 线程中执行，通过 `std::sync::mpsc` 把发现结果、API 快照、流量采样、外部设置同步、设置读取警告和显式请求的 VPN 快照交给 UI。
- AI 入口只在有已保存线路时监听 `127.0.0.1:17893`，并发上限 128。CONNECT 请求只接受域名与 443 端口。使用当前本机 HTTP 或 SOCKS5 入口建立第一跳，再按需在隧道内与二级代理协商。新连接读取最新配置，界面通过 `watch` 读取最近一次 AI 握手结果。
- 已关联控制器时使用规则清单前 100 条内可解析的连续域名规则与 MATCH。命中 DIRECT 的服务交回原线路，REJECT 停止。二级代理地址已知直连或拒绝时停止连接。无法解析的规则和未关联入口的实际出口仍由本机代理决定。
- 手动刷新与周期性轮询共用 worker。每次手动请求分配递增 generation，同时标识本次发现与随后触发的 API 更新；周期性更新使用 generation `0`。UI 忽略被后续请求取代的旧结果，周期结果不会提前清除较新的手动刷新状态。
- 默认独立请求 `/version`、`/configs`、`/proxies`、`/rules`、`/traffic` 五个端点并保留成功字段；任一成功即视为部分可用，其余失败进入 `ApiSnapshot.warning`。只有本轮尝试的端点全部失败才设置总错误。单个请求超时 750 ms，每轮 API 轮询有 1.5 s 总期限，退出时在请求前后及发布更新前检查取消。
- 外部设置文件是已保存监控设置的权威来源。worker 每秒检查一次变化且不写文件；UI 按字段合并外部值与未保存草稿，读取或 schema 警告会持续显示到成功恢复。
- 流量默认来自 `/traffic` 的首个 NDJSON 对象，读取后立即关闭响应，不等待无限数据流结束。基线、计数器重置或缺失数据表示“未知”，不伪装成零；历史最多保留 120 个采样，显式缺失样本可以形成断点，曲线不跨未知区间连线。
- 连接明细默认不请求、不保留；明确勾选本次会话的敏感授权后，才额外请求 `/connections` 并保留最多 20 条样本，活跃连接数与核心内存也仅在此时显示。授权不写入设置，退出即失效。撤销时 UI 在同一帧关闭明细与汇总的显示门，worker 清除 UI 快照中的连接明细；在 `/connections` 阶段开始前撤销会跳过请求。同意检查与请求发送不是原子操作，已经发出的请求无法撤回，但在途响应会被丢弃，不发布或显示。
- VPN 查询只在用户点击“检查 VPN / 分流”后由同一 worker 线程同步执行，不在启动或周期轮询中自动运行。忙状态与结果通过更新通道发布；查询运行期间到达的请求合并为一次后续查询。
- worker 退出等待有界，接口等待最长 1 秒；API 请求和轮询期限共同保证退出握手能在单实例移交的 5 秒预算内完成。
- 系统代理与 TUN 当前只读。AI 分流只影响显式接入的应用。
- `ai-routes.dat` 在当前 Windows 用户下用 DPAPI 加密，原子替换成功后再更新分流。读取异常时阻止覆盖。程序不持久化 API secret、诊断报告或代理备份。
- 后续 workspace、有界异步 worker、完整状态机和凭据管理器均为目标架构，不是 v0.1 已实现能力。

## 2. 目标模块

```text
mihomo-tray/
├─ crates/
│  ├─ app/             # 启动、托盘、窗口、事件循环
│  ├─ core/            # 领域模型、状态机、用例
│  ├─ provider/        # Mihomo / Clash API 客户端
│  ├─ platform-windows/# 注册表、端口、进程、UAC、凭据
│  ├─ storage/         # 设置、备份、日志、凭据
│  └─ ui/              # egui 组件和主题
└─ assets/
```

当前原型对应模块：

- `config.rs` → 配置读取与监听地址语义
- `discovery.rs` → 自动发现、评分与监测
- `endpoint.rs` → 地址解析、规范化与地址族匹配
- `listeners.rs` → Windows 监听端口与进程
- `system_proxy.rs` → 系统代理读取
- `mihomo_api.rs` → 控制器 API
- `settings.rs` → JSON 设置与内嵌的 `autostart` 开机启动模块
- `routing.rs` → 配置 / 运行时路由清单、LocalDefault 链路与上游可用性
- `overlay.rs` / `presets.rs` → 纯规则规划与静态 AI 预设
- `vpn.rs` → 按需 Windows IP Helper 只读查询
- `traffic.rs` / `gui/` → 流量采样、托盘、窗口、路由 UI 与后台 worker
- `main.rs` / `bin/mihomo_dock.rs` → CLI 与 GUI 入口

### 当前路由与规划链路

```text
DiscoveryReport.config_routing ─┐
                                  ├─→ RoutingInventory → 上游选项 / 规则统计
Mihomo /proxies + /rules ─────────┘                         │
                                                            └─→ OverlayPlan → 未应用 YAML
OverlaySettings（仅 Mihomo Dock 设置文件）────────────────────┘
```

- 配置只反序列化到允许保留的类型化字段；忽略代理凭据、provider URL 和其他无关 YAML。`secret` 仅因控制器认证需要而留在内存中，不进入诊断或序列化清单。
- 顶层监听地址遵循 `allow-lan` 与 `bind-address`，命名 `listeners[].listen` 使用自己的默认值。IP 字面量先按规范化值比较，因此展开与压缩的等价 IPv6 地址可以关联；配置通配地址只匹配同地址族，`localhost` 保持歧义且不会被静默改写为确定地址。观察到的通配监听不能证明实际使用了更具体的绑定地址。
- 控制器候选排除同时比较端口、主机和地址族，不再仅按端口删除另一地址族中的有效代理。默认控制器端口不会启用按端口兜底；只有配置中的控制器无效或非本地时，才保留该端口的宽泛排除，并且不会把该端点加入探测目标。
- LocalDefault 必须由完整有效规则中的最终 `MATCH` 解析，并且本地代理端点要通过配置中的监听地址关联；运行模式未知或最终出站不可用时不提供该选项。此外，必须通过监听表证明选中代理与提供运行时清单的已认证控制器监听属于同一个非零 PID。两端都必须是恰好一个不同 PID；缺失、零 PID、多个 PID、仅端点 / 配置相同或进程名相似都不能作为证据，全部失败关闭。
- 命名监听保留声明的代理协议：`mixed` / `http` 为 HTTP，`https` 为 HTTPS，`socks` / `socks5` 为 SOCKS5，其他类型保持未知。顶层 `port` / `mixed-port` 为 HTTP，`socks-port` 为 SOCKS5；Windows `socks=` 和未支持键不会因包含显式 URL scheme 而被升级为已知协议。纯 TCP 观察不提供协议证据。
- 代理协议证据按端点聚合：相同协议只保留首个来源；已知后出现未知证据会变为未知；不同已知协议或既有未知 / 冲突状态不会被后续证据覆盖。只有唯一一致的已知协议才生成复制 URL，未知或冲突时 UI 与托盘拒绝复制。裸 Windows 代理值保留历史 HTTP 解释，显式 scheme 必须与 Windows 协议键一致。
- 运行时保留代理组成员名称。上游可用性要求已加载、启用、非特殊出站；代理组递归解析到至少一个可用成员，检测循环并限制最大深度为 32。
- `OverlayPlan` 是纯函数，只消费草稿与只读清单。它拒绝非 `rule` 模式、无效域名、缺失 / 不可用目标、目标冲突和特殊出站名称，不写文件、不发请求、不重载核心。
- YAML 导出使用 `create_new(true)`，只允许新建文件；已有路径不会被覆盖。

## 3. 自动发现流程

```text
启动
  │
  ├─ 1. 读取设置中的配置路径
  ├─ 2. 读取 Windows 系统代理
  ├─ 3. 读取 HTTP_PROXY / HTTPS_PROXY / ALL_PROXY
  ├─ 4. 解析 YAML：mixed-port / port / socks-port / external-controller
  ├─ 5. 调用 IP Helper 枚举 IPv4 / IPv6 监听端口
  ├─ 6. 通过 PID 查询进程名与可执行文件路径
  ├─ 7. 过滤代理进程：mihomo / clash / sing-box / v2ray / xray / wmsxwd ...
  ├─ 8. 合并候选端口并做有超时的本地 TCP 探测
  ├─ 9. 对候选控制器调用 /version（仅向配置中的控制器发送配置的 secret；其他候选不携带）
  ├─ 10. 综合评分，选择主代理和主控制器
  └─ 11. 发布 DiscoveryReport / StateChanged 事件
```

### 评分权重

| 信号 | 分值 |
|---|---:|
| Windows 系统代理正在使用 | +15 |
| YAML `mixed-port` | +12 |
| 代理进程监听 | +10 |
| YAML `port` | +8 |
| YAML `socks-port` | +6 |
| 环境变量代理 | +4 |
| 本地 TCP 可连接 | +5 |
| 常见代理端口 | +1 |
| 控制器 `/version` 返回 `meta: true` | 单独作为控制器信号 |

评分只用于推荐，不自动修改系统状态。用户锁定首选端口后不再自动切换。

### 持续监测

以下为目标策略，当前 v0.1 尚未实现：

- 窗口隐藏时降低轮询频率，窗口显示时提高刷新率
- 网络切换 / 进程启动：事件触发立即扫描
- 端口、PID、控制器版本、系统代理发生变化时发布事件
- 连续失败 3 次才提示“控制器不可达”，避免瞬时抖动

当前 v0.1 不区分窗口显示 / 隐藏，按设置间隔执行端口发现和 API 轮询，并支持随时手动刷新；控制器整体失败时显示最近一次错误，部分端点失败时保留可用数据并显示警告，没有连续失败计数、事件触发扫描或事件总线。界面重绘已独立改为事件驱动：隐藏或最小化后只运行有界 logic-only 状态同步，后台更新不会形成持续动画或常驻 repaint 心跳。

## 4. 连接状态机

```text
Disconnected
   │ connect(system)
   ▼
Connecting ──失败──> Error / Disconnected
   │ ready
   ▼
ConnectedSystem ◀──guard restore──┐
   │                              │
   │ connect(tun)                 │
   ▼                              │
ConnectedTun ── disconnect ──────┘
   │
   └─ core-only ──> CoreOnly
```

状态包含：

- 核心进程状态
- 控制器状态
- 系统代理状态
- TUN 状态
- 守卫状态
- 当前连接方式
- 最后一次错误

每次操作遵循：

1. 前置检查
2. 保存快照
3. 执行
4. 验证
5. 失败回滚
6. 发布事件

## 5. 系统代理所有权

保存结构：

```json
{
  "schema": 1,
  "owner": "mihomo-dock",
  "created_at": "2026-12-17T15:00:00Z",
  "proxy_enable_exists": true,
  "proxy_enable": 0,
  "proxy_server_exists": true,
  "proxy_server": "",
  "proxy_override": "..."
}
```

规则：

- 只有当前系统代理仍等于本程序设置的值，才允许恢复。
- 如果用户或其他程序修改了系统代理，默认不覆盖，改为提示冲突。
- “保护模式”下才允许主动恢复，并且必须由用户开启。
- 退出时默认恢复本程序接管的系统代理。

## 6. 并发模型

### 当前 v0.1

- UI 线程只处理渲染、用户输入和消息消费。
- `mihomo-poll-worker` 线程串行执行发现、控制器请求、流量采样、设置文件检查和显式请求的 VPN 查询；所有网络与 Windows 查询工作都不阻塞 UI。
- 命令与更新通过无界 `std::sync::mpsc` 通道传递。同一时间最多只有一轮扫描或 API 轮询，重复手动刷新合并为最新 generation。
- 发现候选的本地 TCP 探测使用有界 scoped thread，各自有超时；取消标志在探测前后和结果发布前检查。
- 单实例唤醒由 Windows 命名 event 驱动，不由固定心跳维持；只有 UI 实际消费显示请求后才确认 event。
- 控制器连接和 API secret 仅保存在 worker 内；`DiscoveryReport` 的配置控制器端点与 secret 来自同一次探测快照。

### 目标架构

- API worker 使用有界队列，避免请求堆积
- 端口扫描独立 worker，避免阻塞 UI
- 节点测速使用并发限制，默认 8
- 所有共享状态通过 `Arc<RwLock<...>>` 或消息总线更新
- 事件类型：
  - `DiscoveryCompleted`
  - `CoreStateChanged`
  - `ProxyStateChanged`
  - `NodesUpdated`
  - `TrafficSampled`
  - `ConnectionsUpdated`
  - `OperationFinished`
  - `ErrorOccurred`

## 7. 存储布局

```text
%APPDATA%\MihomoDock\
├─ settings.json
├─ proxy-backup.json
├─ profiles.json
├─ logs\
│  ├─ app-2026-12-17.log
│  └─ core-2026-12-17.log
└─ cache\
   ├─ discovery.json
   └─ node-latency.json
```

凭据：

- ISP 与住宅代理的可选认证信息 → 当前 Windows 用户的 DPAPI
- 可选 API secret → Windows Credential Manager
- 不写入明文 settings.json

便携模式：

```text
<exe-dir>\
├─ mihomo-tray.exe
├─ config.yaml
├─ data\
│  ├─ settings.json
│  └─ logs\
```

## 8. 安全边界

- 默认只连接 `127.0.0.1` / `::1` 控制器
- 远程控制器需要手动添加并确认
- 所有日志输出经过脱敏
- 订阅 URL、secret、节点密码默认打码
- 进程终止只允许本程序启动的、带所有权标记的核心
- TUN 操作通过按需 UAC 提权
- 安装包和更新包使用代码签名

## 9. 性能策略

### 当前 v0.1

- Release 使用 `opt-level = "s"`、LTO、strip
- 不启动 WebView、不内嵌浏览器
- 流量历史固定为最近 120 个采样，不持续增长
- `eframe` / `glow` 渲染器随进程常驻；隐藏或最小化后走 logic-only 路径，不持续请求重绘，后台 worker 或单实例唤醒才触发更新
- 设置文件检查每秒最多一次，网络请求和退出等待均有明确上限
- 2026-12-18 路由 / VPN / 连接隐私批次发布构建：`mihomo-dock.exe` 为 6,389,248 字节（SHA-256 `674ccf9c1bd386373db8f96ba9b71ea7c840df65d53f2dda182e57bcd429caa6`），`mihomo-tray.exe` 为 1,583,616 字节（SHA-256 `b53a36f03792e905202c3a7a3f4c6c2ff2537f15cac25f9ed7bae6d4a0a385c3`）。GUI 尚未启动，CLI 已在 scratch mock 上完成无界面冒烟；路由 / VPN / 连接隐私 GUI 运行验收仍待完成，隐藏空闲工作集 < 60 MiB 仍为待验收目标。

#### 2026-12-18 内存测量与未决边界

本机旧版 GUI 进程隐藏时的工作集约 110 MiB，私有工作集约 73 MiB，Private Bytes 约 150 MiB。仅创建并最小化一个空 `eframe` / `glow` 窗口的对照进程已达约 65.4 MiB 工作集，因此不能把当前差距归因于流量图、托盘或单个 HTTP 客户端。保留中文回退所需的 `system_fonts` 约增加 2.3 MiB 工作集，不应当以删除中文支持换取指标。

在独立 scratch 原型中验证了“常驻托盘 / worker + 按需创建 eframe”的边界：

| 阶段 | 工作集 | 私有工作集 | Private Bytes |
|---|---:|---:|---:|
| 首次显示前的冷隐藏 | 13.4 MiB | 2.1 MiB | 2.8 MiB |
| 第一次隐藏后 | 71.0 MiB | 36.7 MiB | 55.8 MiB |
| 第二次隐藏后 | 75.9 MiB | 41.6 MiB | 59.3 MiB |
| 第三次隐藏后 | 76.2 MiB | 41.8 MiB | 62.7 MiB |

该原型证明按需创建能降低冷隐藏占用，但关闭 eframe 会话不会可靠回收已加载的渲染模块，四次显示 / 隐藏还存在增长；它不满足“显示过并隐藏后仍 < 60 MiB 工作集”的目标。规范项目尚未采用这一架构。后续仅在 scratch 中评估独立渲染子进程边界，不会在测量证明之前改动正式进程模型。

2026-12-18 补充调研给出的候选顺序是：先测量独立的 renderer-helper 进程边界（owner 不依赖 GUI 渲染栈，helper 显示时启动、隐藏后退出并回收，使用 Job Object 防止残留），再单独测试关闭 OpenGL 硬件加速，最后才考虑原生 Win32 / Direct2D 探针。隐藏态延迟重建路由清单和缩减通道 backlog 只能作为辅助。上述方案均未实施到正式构建，也未证明可以达到 < 60 MiB；任何后续实验都必须使用隔离的 scratch `APPDATA`、本地 mock 和四轮以上显示 / 隐藏测量，同时核验 helper 退出、未保存草稿、单实例 5 秒交接与隐私授权不丢失。

验收时必须注明指标含义：工作集包含可共享页，不等同于私有工作集或 Private Bytes。本项目的 < 60 MB 验收目标按 Windows 任务管理器口径记录为工作集 60 MiB；私有工作集通过 `GetProcessMemoryInfo` 的 `PROCESS_MEMORY_COUNTERS_EX2::PrivateWorkingSetSize` 读取，`PrivateUsage` 对应的是 Private Bytes。当前同时记录三者，不把 Private Bytes 偶然低于 60 MiB 报告成工作集达标；也不使用 `SetProcessWorkingSetSize` 之类仅临时修剪工作集的表面优化。

### 目标扩展

- 连接列表分页，默认最多显示 500 条
- 节点测速结果缓存 60 秒
- 在已实现的事件驱动界面重绘基础上，进一步研究隐藏状态下的自适应轮询间隔

## 10. 测试策略

- 单元测试：地址解析、配置解析、端口字节序、评分、状态机、协议证据聚合、监听地址族与控制器排除、LocalDefault PID 所有权证明
- 无界面 egui 回归：启用 AccessKit 后合成点击敏感授权开关，验证同帧撤销时保留明细和连接汇总从绘制文本及无障碍树中消失，且后续帧保持干净
- 集成测试：使用本地 mock Mihomo API 验证默认轮询不含 `/connections`、阶段前撤销跳过请求、在途响应撤销后丢弃，以及流量未知值语义
- Windows 集成测试：监听端口、注册表、进程路径
- Windows CI：`.github/workflows/windows-checks.yml` 使用 `--locked` 运行格式检查、GUI / 非 GUI 全目标测试与检查、严格 Clippy 和发布构建；不连接真实控制器或修改系统状态
- 手动测试：
  - 系统代理开 / 关 / 恢复
  - 与其他 VPN 客户端共存
  - TUN 开关与 UAC 取消
  - 多配置切换
  - 订阅更新失败回滚
  - 开机启动与便携模式
