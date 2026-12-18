# Mihomo Dock

轻量、原生、可自动发现代理端口与节点的 Windows 托盘控制台。

项目目录：`E:\Github项目\mihomo-tray`

构建输出目录：`E:\codex-workspaces\mihomo-tray\target`（本机使用独立 ASCII 路径）
产品代号：**Mihomo Dock**（延续 `mihomo-tray` 工程名）

## 目标

把当前分散在 PowerShell 脚本里的托盘、代理开关、守护、内核看护、订阅刷新和面板能力，收敛成一个 Rust 可执行程序：

- 不依赖 Python / PowerShell 运行时
- 自动发现系统代理、代理端口、Mihomo 控制器和节点
- 一个窗口完成连接、节点、流量、订阅和设置
- 所有可能影响系统网络的操作都有备份、确认和回滚
- 默认只观察，不擅自接管其他客户端

## 当前进度

- [x] Rust 工具链与 MinGW-w64 环境
- [x] 自动读取 Windows 系统代理（只读）
- [x] 原生扫描 IPv4 / IPv6 监听端口与进程
- [x] 识别 Mihomo / Clash / sing-box / v2ray / wmsxwd 等进程
- [x] 从 YAML 配置读取代理端口、控制器和 API secret
- [x] 调用 Mihomo `/version`、`/configs`、`/proxies`、`/connections`；GUI 不使用 `/traffic` 数据流
- [x] 代理组、当前节点和节点数量一览
- [x] 持续监测端口、控制器和系统代理变化
- [x] `detect`、`doctor`、`nodes`、`watch`、`snapshot`、`api` 诊断命令
- [x] 原生托盘、紧凑面板、设置页、单实例唤醒与关闭到托盘
- [x] 主题：浅色 / 深色 / 跟随系统；实时流量曲线与数据表
- [ ] 完成本机托盘、设置、后台刷新与内存验收
- [ ] 系统代理 / TUN / 仅内核状态机
- [ ] 节点管理、测速、流量与连接管理
- [ ] 订阅、账号、多内核与自动守护
- [x] 当前用户开机启动（显式开启，不覆盖其他程序的启动项）
- [ ] 安装包、签名与自动更新

> 当前 GUI 版本只观察系统代理与 TUN 状态，不修改它们。托盘、设置和内存验收仍在进行；未完成的验收不会提前标记为通过。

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

## 使用

### 原生托盘

```powershell
# 按已保存设置启动；默认启动时隐藏到托盘
E:\codex-workspaces\mihomo-tray\target\release\mihomo-dock.exe

# 仅本次新主实例强制隐藏到托盘（不会改写设置）
E:\codex-workspaces\mihomo-tray\target\release\mihomo-dock.exe --minimized
```

- 左键托盘图标显示 / 隐藏面板，右键打开原生菜单。
- `--minimized` 只影响本次启动的主实例，不会改变正在运行实例的窗口状态。
- 正常运行期间再次启动 `mihomo-dock.exe` 会唤醒已有实例，然后新进程退出。
- 若已有实例正在退出，新进程最多等待 5 秒；旧实例完成退出后，新进程成为主实例并保留本次启动的窗口显示请求。超过 5 秒仍未完成退出时，新进程报错退出。
- 默认关闭窗口只隐藏到托盘；从托盘菜单选择“退出”才会结束程序。
- 按 `Esc` 隐藏面板；设置页按 `Esc` 返回面板。
- 设置保存在 `%APPDATA%\MihomoDock\settings.json`。
- 开机启动注册在 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\MihomoDock`；只在用户明确开启时写入，命令为 `"<exe>" --minimized`。

### 只读诊断 CLI

```powershell
$cli = "E:\codex-workspaces\mihomo-tray\target\release\mihomo-tray.exe"

# 自动发现当前机器的代理端口、控制器和进程
& $cli detect --config D:\mihomo\config.yaml

# 诊断配置、控制器、代理端口和系统代理是否一致
& $cli doctor --config D:\mihomo\config.yaml

# 输出控制器、节点组和连接快照
& $cli snapshot --config D:\mihomo\config.yaml --json

# 查看代理组、当前节点和节点数量
& $cli nodes --config D:\mihomo\config.yaml

# 持续监测端口、控制器和系统代理变化
& $cli watch --config D:\mihomo\config.yaml --interval 5

# 调用只读 API；`/traffic` 只读取首个 NDJSON JSON 对象后退出
& $cli api --config D:\mihomo\config.yaml /proxies
```

GUI 不打开 `/traffic` 数据流，而是读取 `/connections` 返回的累计计数器，按采样间隔差分计算上下行速率。首次基线、计数器重置或累计字段缺失时显示“未知”，不会把缺失数据当成零。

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
- [现有脚本迁移方案](docs/MIGRATION.md)
- [实施路线](docs/ROADMAP.md)

## 安全说明

- API secret 只从配置读取到内存，不写入日志。
- 诊断 JSON 不输出 secret。
- 自动发现阶段只做本地 TCP 连接和本地控制器 API 请求。
- 正式版接管系统代理前必须保存原状态，并且只恢复本程序自己设置过的状态。
