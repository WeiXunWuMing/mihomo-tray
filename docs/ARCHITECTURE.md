# 技术架构

> 第 1 节区分当前 v0.1 实现与目标选型，第 2–10 节描述完整产品目标架构。当前版本是单 crate，GUI 网络工作由专用 `std::thread` + `std::sync::mpsc` worker 承担；尚未拆分为 workspace，也没有实现 Tokio 有界 worker、`tracing` 文件日志、凭据管理器或完整状态机。

## 1. 技术选型

| 层 | 选型 | 理由 |
|---|---|---|
| 语言 | Rust | 原生、低内存、易测试、单文件发布 |
| 托盘 | `tray-icon` | 原生 Windows 托盘，无 WebView |
| GUI | `eframe` / `egui` | 纯 Rust、跨平台、二进制体积可控 |
| Windows API | `windows-sys` / `winreg` | 注册表、端口、进程、TUN 辅助 |
| HTTP | `reqwest` blocking client | 当前由后台 worker 调用 Mihomo REST API，不阻塞 UI |
| 配置 | `serde_yaml` / `serde_json` | YAML 配置与 JSON 设置 |
| 异步 | 专用线程 + `std::sync::mpsc` | 当前实现；Tokio 有界 worker 是后续目标 |
| 存储 | JSON 设置文件 | 当前实现；凭据管理器是后续目标 |
| 日志 | 启动错误输出到 stderr | 当前无文件日志；滚动文件和 `tracing` 是后续目标 |
| 安装 | MSI / ZIP + 签名 | 后续目标；当前只提供 release 可执行文件 |

当前版本是单 crate 模块化结构，尚未拆分为 workspace。

### 当前 v0.1 实现边界

- GUI 入口为 `mihomo-dock`，CLI 入口为 `mihomo-tray`；CLI 构建不依赖 GUI。
- 启动时先通过 Windows 命名 mutex / event 获取单实例所有权，再由主实例读取 `%APPDATA%\MihomoDock\settings.json`。
- `tray-icon` 提供原生托盘和菜单；`eframe` 提供紧凑面板与设置视图。
- 网络请求在专用 `mihomo-poll-worker` 线程中执行，通过 `std::sync::mpsc` 把发现结果、API 快照、流量采样、外部设置同步和设置读取警告交给 UI。
- 手动刷新与周期性轮询共用 worker。每次手动请求分配递增 generation，同时标识本次发现与随后触发的 API 更新；周期性更新使用 generation `0`。UI 忽略被后续请求取代的旧结果，周期结果不会提前清除较新的手动刷新状态。
- 四个控制器端点分别请求并保留成功字段；任一成功即视为部分可用，其余失败进入 `ApiSnapshot.warning`。只有四个端点全部失败才设置总错误。单个请求超时 750 ms，每轮 API 轮询有 1.5 s 总期限，退出时在请求前后及发布更新前检查取消。
- 外部设置文件是已保存监控设置的权威来源。worker 每秒检查一次变化且不写文件；UI 按字段合并外部值与未保存草稿，读取或 schema 警告会持续显示到成功恢复。
- 流量来自 `/connections` 的累计计数器。基线、计数器重置或缺失数据表示“未知”，不伪装成零；历史最多保留 120 个采样，显式缺失样本可以形成断点，曲线不跨未知区间连线。
- worker 退出等待有界，接口等待最长 1 秒；API 请求和轮询期限共同保证退出握手能在单实例移交的 5 秒预算内完成。
- 系统代理与 TUN 当前只读；没有进程管理、连接控制、订阅、凭据存储或文件日志。
- 当前持久化数据只有设置文件，不保存 API secret、诊断报告或代理备份。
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

- `config.rs` → 配置读取
- `discovery.rs` → 自动发现、评分与监测
- `endpoint.rs` → 地址解析与规范化
- `listeners.rs` → Windows 监听端口与进程
- `system_proxy.rs` → 系统代理读取
- `mihomo_api.rs` → 控制器 API
- `settings.rs` → JSON 设置与内嵌的 `autostart` 开机启动模块
- `traffic.rs` / `gui/` → 流量采样、托盘、窗口与后台 worker
- `main.rs` / `bin/mihomo_dock.rs` → CLI 与 GUI 入口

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
- `mihomo-poll-worker` 线程串行执行发现、控制器请求、流量采样和设置文件检查；网络工作不阻塞 UI。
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

- wmsxwd 账号密码 → Windows Credential Manager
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
- 当前 exe 约 6 MB；隐藏空闲工作集 < 60 MiB 仍为待验收目标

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

验收时必须注明指标含义：工作集包含可共享页，不等同于私有工作集或 Private Bytes。本项目的 < 60 MB 验收目标按 Windows 任务管理器口径记录为工作集 60 MiB；私有工作集通过 `GetProcessMemoryInfo` 的 `PROCESS_MEMORY_COUNTERS_EX2::PrivateWorkingSetSize` 读取，`PrivateUsage` 对应的是 Private Bytes。当前同时记录三者，不把 Private Bytes 偶然低于 60 MiB 报告成工作集达标；也不使用 `SetProcessWorkingSetSize` 之类仅临时修剪工作集的表面优化。

### 目标扩展

- 连接列表分页，默认最多显示 500 条
- 节点测速结果缓存 60 秒
- 在已实现的事件驱动界面重绘基础上，进一步研究隐藏状态下的自适应轮询间隔

## 10. 测试策略

- 单元测试：地址解析、配置解析、端口字节序、评分、状态机
- 集成测试：使用本地 mock Mihomo API
- Windows 集成测试：监听端口、注册表、进程路径
- 手动测试：
  - 系统代理开 / 关 / 恢复
  - 与其他 VPN 客户端共存
  - TUN 开关与 UAC 取消
  - 多配置切换
  - 订阅更新失败回滚
  - 开机启动与便携模式
