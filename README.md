# Mihomo Standalone Rules Kit

这是一个基于官方 Mihomo 内核的轻量分流交付包。它不包含账号、订阅链接、节点、ISP 或住宅代理凭据。

## 两种使用方式

- Windows 独立包使用 `Windows/tools/import.cjs` 导入 Clash/Mihomo YAML。
- WMSXWD 模式使用对应订阅请求头，并识别订阅中带“客户端”标记的节点。
- 普通模式适用于其他 Clash、Mihomo 或 Clash Verge 订阅。
- 在 Zashboard 的「全部 → 🚀 节点选择」中可选所有订阅节点。美国 05 会排在普通节点列表前面，客户端组内部保留订阅顺序，已记住的选择优先。
- 选择 `🔒 WMSXWD 客户端` 后，在「节点组」中切换专用节点。「🔗 AI 前置」可单独指定二跳代理使用的 VPN 节点。

## 分流顺序

Windows 模板先处理下载域名，再处理下载规则集，然后处理 AI 服务，最后保留通用规则和兜底规则。

- `download`、`download-extra`、`game-download` 使用本地 Sukka 规则快照。
- 下载规则的出口是 VPN 单跳，不经过 ISP 或住宅代理。
- AI 服务可以选择 VPN、ISP 或住宅代理。
- 每个新增路由后紧跟 `REJECT` 断路规则，避免失败连接继续落入后续出口。
- 规则模式、TUN、DNS、系统代理和 Windows 服务默认不启用。

## 安全边界

导入器只接受审核过的节点字段，不导入订阅中的脚本、规则、监听器、DNS 或 TUN 设置。WMSXWD 使用域名作为服务器地址时，只有订阅自身提供匹配的 IPv4 hosts 映射才会保留该节点。

当前仓库不保存 `private/config.yaml`、`cache.db`、订阅令牌、代理密码、Mihomo 二进制或 Node.js 运行时。完整 Windows 包在本机交付目录中生成，使用前请核对包内文件和哈希。

## 流量统计

在 Windows 管理菜单选择“5 流量统计”，或在包目录运行 `tools\node.exe tools\stats.cjs`。工具只读取本机 Mihomo 控制器的 `/connections`，按域名累计采样期间的上传、下载字节数，并把规则为空、MATCH、UNKNOWN 的连接列入“未命中”清单，报告写入 `reports/traffic-stats.json`。

统计功能只读取连接表，不自动修改规则、配置、TUN、DNS 或路由。代理服务本身会按开关联动 Windows 系统代理。短连接可能在采样间隔外消失，IP 字面量连接不会列入域名统计。

## 面板控制中心

双击 `Windows/MihomoLauncher.exe` 即可静默启动内核并打开已自动连接的 Zashboard。首次启动会先生成只含 `DIRECT` 的临时基础配置，不会自动创建桌面快捷方式。需要时在面板“设置”的“桌面快捷方式”卡片中主动创建，快捷方式使用 Mihomo 内核图标。首次配置在面板“设置”中导入普通或 WMSXWD 订阅，再保存 ISP / 住宅代理。WMSXWD 官网若只提供 HTTP 地址，面板会要求勾选一次风险确认后才请求原地址。这里还可以启动或停止本工具的 Mihomo、设置当前用户开机自启、开启流量统计、检查并更新 GitHub 规则，并查看或编辑完整 `private/config.yaml`。代理服务开启时会自动把 Windows 系统代理指向 `127.0.0.1` 加上面板设置的代理端口，默认端口为 `17901`，关闭时恢复开启前的设置。

配置关系保持简单。Mihomo 读取 `private/config.yaml`，Zashboard 只是本地控制面板。换订阅时先关闭“代理服务”，重新导入并保存配置，再重新启动代理。专业用户可以直接编辑 `private/config.yaml`，保存前会执行 Mihomo 官方校验。

配置编辑会先执行官方内核校验，代理运行时禁止覆盖配置。所有控制接口只绑定 `127.0.0.1`，凭据不会发送到网络。Windows 系统代理由“代理服务”开关联动管理，开机自启只负责静默启动本工具内核。
## Clash Verge Rev

`Clash-Verge-Rev.js` 是在原订阅扩展脚本中增加 AI 二跳和下载例外的通用脚本。它保留原订阅规则，并创建 `WMSXWD · 客户端` 组和各 AI 服务组。不要同时运行 Windows 独立包和扩展脚本。

## 本地验证

在完整 Windows 包中运行 `tools/node.exe tools/check.cjs`。测试只使用回环模拟代理和隔离端口，不修改系统代理、TUN、DNS 或路由。


