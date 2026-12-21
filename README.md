# Mihomo Standalone

Windows x64 便携版。用 Mihomo 执行分流，在本机 Zashboard 面板管理订阅、节点、可选的 ISP 或住宅代理，以及版本更新。

**[下载最新正式版](https://github.com/WeiXunWuMing/mihomo-tray/releases/latest)**　·　[使用说明](Windows/使用说明.txt)　·　[分流规则](docs/routing.md)　·　[流量统计](docs/traffic.md)

## 选择下载文件

| 使用场景 | 操作 |
| --- | --- |
| 首次使用 | 在 Releases 下载以 `Windows-x64.zip` 结尾的完整包。解压到自己的本地 NTFS 目录，双击 `MihomoLauncher.exe`。 |
| 从 R7、R8 或 R9 升级 | [下载一次性补丁](https://github.com/WeiXunWuMing/mihomo-tray/releases/download/R10/Mihomo-Standalone-R10-Windows-x64-Upgrade.zip)。备份原目录，先关闭流量统计和代理服务，关闭旧页面，再将补丁内容覆盖到原启动器所在目录。重新双击启动器。 |
| 已安装 R10 或更高版本 | 打开右下角 **设置 → 软件更新 → 检查软件和内核更新**，核对版本和更新说明后再决定安装。 |
| 已使用 Clash Verge Rev | 可单独使用 [订阅扩展](integrations/clash-verge/README.md)，无需启动独立版。 |

GitHub 自动生成的 Source code 包缺少运行组件。组件压缩文件和版本清单供程序读取，用户只需下载相应的 ZIP 文件。

## 第一次使用

1. 在本机面板右下角打开 **设置**。首次启动没有订阅节点，初始化配置只提供直连。启动代理服务会修改当前用户的 Windows 系统代理，正常关闭时恢复先前值。避免同时开启多个管理系统代理的程序。
2. 在 **订阅导入** 选择对应类型，导入本地文件或粘贴订阅地址。优先使用 HTTPS。检查已导入的节点数，再打开代理服务。
3. 在 **节点选择** 中选定出口。需要二跳时，按服务商实际提供的协议填写 ISP 或住宅代理，也可粘贴完整配置后核对。**AI 前置** 选择第一跳，**AI 链路** 选择第二跳。未配置第二跳时可直接使用订阅节点。
4. 在连接页确认实际流量走向。统计需主动开启，采样可能漏掉短连接，未命中清单仅供人工审核。

## 更新和恢复

- **规则与分组** 单独检查下载和域名规则。更新软件不会替换个人规则。
- **软件更新** 分别显示控制中心、启动器、Mihomo 和 Zashboard 的版本。启动检查默认关闭，即使开启也需手动确认安装。使用公开发布文件，无需 GitHub 账号。
- 安装程序先验证版本签名和组件摘要。安装期间会短暂停止代理，远程操作时建议延后。普通安装或重启失败会尝试回滚，备份位于本机私有目录。断电、文件锁或磁盘故障可能需要手动恢复。
- 如果旧版升级后界面没有变化，先确认打开的是升级目录中的启动器。关闭统计和代理，再重新启动并刷新面板。

## 隐私与开源组件

只分享正式发布的原始压缩包。使用过的目录包含明文节点凭据、控制密钥、缓存、备份和访问统计。请勿上传个人配置、订阅链接、日志、未脱敏的截图或统计报告。HTTP 订阅存在明文传输风险。

[Windows 源码](Windows/) · [发布与验证](docs/releasing.md) · [Mihomo](https://github.com/MetaCubeX/mihomo) · [Zashboard](https://github.com/Zephyruso/zashboard) · [Sukka 规则](https://github.com/SukkaW/Surge)

发行包的 `licenses` 目录包含第三方组件版权说明、版本和来源。
