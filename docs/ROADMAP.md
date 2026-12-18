# 实施路线

## Phase 0：设计奠基（已完成）

- [x] 检查现有托盘、控制、守卫、看护脚本
- [x] 安装 Rust 与 MinGW-w64
- [x] 创建 `E:\codex-workspaces\mihomo-tray`
- [x] 完成产品、功能、界面、架构和迁移设计
- [x] 完成界面原型

## Phase 1：诊断内核（已完成）

- [x] Windows 系统代理读取
- [x] IPv4 / IPv6 监听端口扫描
- [x] PID → 进程名 / 路径
- [x] 代理进程识别
- [x] YAML 配置读取（兼容 BOM 和多文档）
- [x] Mihomo API 客户端
- [x] 代理组、当前节点和节点数量一览
- [x] 持续监测端口、控制器和系统代理变化
- [x] 自动发现与评分
- [x] `detect` / `doctor` / `nodes` / `watch` / `snapshot` / `api`
- [x] 单元测试

验收：

```powershell
cargo test --all-targets
cargo run -- detect --config D:\mihomo\config.yaml
cargo run -- doctor --config D:\mihomo\config.yaml
cargo run -- nodes --config D:\mihomo\config.yaml
```

当前机器结果：主代理 `7891`、主控制器 `9090`（v1.19.30）、副控制器 `9092`（v1.19.33），系统代理与推荐端口一致。

## Phase 2：原生托盘与紧凑面板（验收中）

- [x] 引入 `tray-icon` + `eframe`
- [x] 单实例与消息循环
- [x] 托盘图标状态
- [x] 紧凑面板 UI
- [x] 设置页
- [x] 开机启动 / 最小化到托盘
- [x] 主题：浅色 / 深色 / 跟随系统
- [x] 设置持久化
- [ ] 完成托盘交互、后台刷新与退出验收
- [ ] 连续空闲工作集（Windows working set）达到 < 60 MiB，同时记录私有工作集与 Private Bytes

验收：

- 不出现 PowerShell / Python 窗口
- 左键打开面板，右键菜单正常
- 关闭面板不退出程序
- exe < 15 MB，连续空闲工作集（Windows working set）< 60 MiB；同时记录私有工作集与 Private Bytes

## Phase 3：连接控制

- [ ] 系统代理备份 / 恢复 / 回滚
- [ ] 连接状态机
- [ ] 系统代理 / TUN / 仅内核
- [ ] 核心启动 / 停止 / 重启
- [ ] 端口锁定与冲突提示
- [ ] 守卫：关闭 / 观察 / 保护
- [ ] UAC 按需提权

验收：

- 切换失败自动恢复
- 不覆盖其他程序设置的代理
- 退出后可恢复原代理
- TUN 操作有明确权限提示

## Phase 4：节点、流量、连接

- [x] 只读代理组、当前节点和节点数量一览
- [ ] 完整节点列表、搜索、收藏与节点切换
- [ ] 测速与最快节点
- [x] 实时流量曲线与数据表（内存保留最近 120 个采样）
- [ ] 连接列表与关闭连接
- [ ] 长期流量历史
- [ ] 节点切换事件

验收：

- 节点操作与 zashboard 同步
- 测速有并发限制和超时
- 界面刷新不阻塞
- 大数据量下列表仍流畅

## Phase 5：订阅与多核心

- [ ] 订阅 URL 管理
- [ ] 更新前备份、失败回滚
- [ ] 用量 / 到期时间
- [ ] wmsxwd 账号兼容
- [ ] 多配置 / 多核心管理
- [ ] 自动看护与退避重启
- [ ] Windows Credential Manager

验收：

- secret 和账号密码不明文存储
- 订阅失败不破坏现有配置
- 多核心状态独立且清晰

## Phase 6：发布

- [x] 诊断 JSON 脱敏
- [ ] 文件日志与可导出的脱敏诊断报告
- [ ] 通知与热键
- [ ] 安装包 / 便携包
- [ ] 代码签名
- [ ] 自动更新
- [ ] 旧脚本迁移工具
- [ ] 用户文档

验收：

- 全新 Windows 机器可安装运行
- 升级不丢失设置
- 诊断报告不含敏感信息
- 旧方案可一键回滚
