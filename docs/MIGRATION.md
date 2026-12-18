# 现有脚本迁移方案

## 1. 对应关系

| 当前文件 | 新程序模块 | 迁移方式 |
|---|---|---|
| `start-tray.py` / `start-tray.ps1` | `app::launcher` | 由 Rust 启动器和开机启动项替代 |
| `mihomo-tray.ps1` | `app::tray` + `ui::compact` | 原生托盘和紧凑面板 |
| `mihomo-control.ps1` | `core::connection` + `provider` | 拆成可测试的状态机和 API 客户端 |
| `proxy-guard.ps1` | `platform::proxy_guard` | 改为关闭 / 观察 / 保护三种策略 |
| `mumu-iproyal/start-relay.ps1` | `core::supervisor` | 多内核看护，路径不再写死 |
| `panel-tun.ps1` | `provider::panel_sync` | 可选模块，默认关闭 |
| `refresh-wmsxwd.ps1` | `provider::subscription` | 先兼容调用，后续原生实现 |
| `zashboard/` | 外部面板 | 保留，自动使用当前控制器地址 |

## 2. 迁移原则

1. **不直接覆盖现有脚本**：新项目独立运行。
2. **先只读，后接管**：第一轮只做自动发现和诊断。
3. **不停止旧看护**：确认新程序稳定前，旧脚本继续运行。
4. **配置只读导入**：第一版不自动改写 `D:\mihomo\config.yaml`。
5. **可随时回滚**：保留旧启动方式和系统代理备份。

## 3. 当前机器导入建议

新程序首次启动时自动识别：

```text
主配置: D:\mihomo\config.yaml
主代理: 127.0.0.1:7891
主控制器: 127.0.0.1:9090
副代理: 127.0.0.1:7890（wmsxwd）
前置入口: 127.0.0.1:7899 / 7900
副控制器监听: 127.0.0.1:9092
```

注意：副控制器可能使用不同 secret。新程序应显示“监听但未认证”，不能误判为故障。

## 4. 共存阶段

### 阶段 A：观察模式

- 新托盘与旧托盘可同时运行
- 新程序只读取状态
- 不修改系统代理
- 不启动 / 停止内核
- 对比两边的端口、节点、流量和控制器状态

### 阶段 B：单控制器接管

- 在设置中锁定主核心：`D:\mihomo\mihomo-windows-amd64-v3-go125.exe`
- 锁定配置：`D:\mihomo\config.yaml`
- 关闭新程序的自动启动核心功能
- 仅让新程序管理系统代理和 UI

### 阶段 C：完整接管

- 停止旧托盘脚本
- 停止旧 `proxy-guard.ps1`
- 停止旧 `start-relay.ps1`
- 由新程序负责核心看护和代理守卫
- 保留旧脚本作为回滚方案

## 5. 切换检查清单

- [ ] 新程序连续运行 30 分钟无异常
- [ ] 系统代理开关测试通过
- [ ] 关闭新程序后系统代理能恢复
- [ ] 节点列表与 zashboard 一致
- [ ] 流量数据正常
- [ ] 订阅刷新失败能保留旧配置
- [ ] TUN 开关测试通过（如需要）
- [ ] 与 wmsxwd 共存时策略符合预期
- [ ] 开机启动测试通过
- [ ] 旧脚本回滚方案仍可执行

## 6. 回滚方案

以下是计划中的完整接管回滚流程；当前只读版本尚不生成代理备份或文件日志。

如果新程序出现异常：

1. 退出 Mihomo Dock。
2. 运行旧的 `start-tray.ps1` 或桌面快捷方式。
3. 如果系统代理未恢复，使用 `D:\mihomo\mihomo-control.ps1` 中的恢复逻辑或手动改回原地址。
4. 完整接管后检查 `%APPDATA%\MihomoDock\proxy-backup.json`（未来行为，当前版本不生成该文件）。
5. 完整接管后保留新程序诊断日志，便于定位问题（未来行为；当前版本没有文件日志）。

## 7. 后续清理

稳定后可以归档：

- `start-tray.py`
- `start-tray.ps1`
- `mihomo-tray.ps1`
- `proxy-guard.ps1`
- `mumu-iproyal/start-relay.ps1`

但不要删除：

- `config.yaml` 及备份
- `mihomo-control.ps1`（应急恢复）
- `refresh-wmsxwd.ps1`（兼容期）
- `zashboard/`
- 内核和 geo 数据
