# 规则检查结果

当前模板按以下顺序组织规则。

1. 静态下载域名例外
2. 直连规则（Steam、NVIDIA 美国下载主机和指定 Windows 更新域名）
3. `RULE-SET,download`
4. `RULE-SET,download-extra`
5. `RULE-SET,game-download`
6. 手动更新的 ISP、住宅、AI 域名规则集（依次匹配）
7. 21 个 AI 服务域名
8. 原有通用规则
9. 最终兜底

## 更新分流规则

进入「设置 → 规则与分组」，点击「检查规则更新」。核对变更后点击「立即更新规则」。运行中的内核会热加载分流变更。仅更新系统代理绕过列表时无需重载内核。升级控制中心本身不改现有规则。

[proxy-bypass.json](../Windows/rules/proxy-bypass.json) 的 `proxyBypass` 随签名清单下发，应用后保存在本机同名规则文件。本工具接管 Windows 系统代理时，在 `<local>` 后按顺序追加这些域名，用分号分隔。旧规则没有该字段或列表为空时只写 `<local>`。使用游戏加速器时，请先开始加速，再启动 Steam。

R19 起，检查时先验证发布者的 Ed25519 签名，再核对每份文件的 SHA-256 摘要。签名无效或文件与清单不符时保留本机配置，之前的更新预览也会失效。若刚发布时遇到文件不一致，请稍后重新检查。签名验证文件来源和内容，不能识别整套旧签名文件的重放。

[direct.yaml](../Windows/rules/direct.yaml) 的 `rules` 直接合并到本机 `private/config.yaml` 的 `rules`，排在通用下载规则集前。打包时同一份规则会写入新安装的配置模板。只有交给 Mihomo 的匹配流量走 DIRECT，不会启动加速器、修改 Windows 代理例外或开启 TUN。退出 Mihomo 仍会中断经它建立的连接。

维护时可用 `GEOSITE,steam,DIRECT`，以及 [routes.cjs](../Windows/tools/routes.cjs) 允许的域名和精确 CDN 主机。最多 128 条，发布 `rules: []` 可撤销同步的直连规则。分类数据来自本机 geosite.dat。旧的 steam.yaml 仅保留给 R14。

从 0.1.1 起，控制中心在同步非空直连列表时追加 `us.download.nvidia.com` 精确匹配，以及 `download.windowsupdate.com` 和 `prod.do.dsp.mp.microsoft.com` 两条后缀匹配。其他 NVIDIA 下载主机仍走下载节点。为兼容旧版的 Steam 校验，这三条例外随控制中心发布，`direct.yaml` 仍只包含 Steam 规则。发布空列表会一并撤销这些例外。

本机 `x-kit-direct` 记录同步的条数与摘要。旧版 `x-kit-steam` 在规则变化时自动迁移。手动添加的规则请放在同步区段之外。区段发生冲突时更新会停止，保留原配置。

## 下载与二跳

[补充下载列表](../Windows/rules/non_ip-download.txt) 精确匹配 `muse.ai`、`hatch-api.meta.ai`、`hatch.metaaivm.com`、`meta.graph.meta.com` 和 `services.helium.imput.net`。下载节点默认跟随「节点选择」，单独指定下载节点时，这些主机也会随之切换。

下载流量默认走 `📥 下载节点`。手动更新只接收公开仓库 `Windows/rules/` 下的三份下载列表和域名规则文件。域名文件 `isp.yaml`、`residential.yaml`、`ai.yaml` 分别指向 `ISP`、`住宅`、`🤖 AI 链路`。每条 `DOMAIN` 或 `DOMAIN-SUFFIX` 后必须紧跟同条件的 `REJECT`。例如 `isp.yaml` 可以写成

```yaml
rules:
  - DOMAIN-SUFFIX,ippure.com,ISP
  - DOMAIN-SUFFIX,ippure.com,REJECT
```

面板将条件保存为本地配置中的 `kit-isp`、`kit-residential` 和 `kit-ai` 内联规则集。指定出口的域名独立于 AI 组选择，移除出口时保留拒绝保护。住宅和 AI 文件可暂不发布，远端文件缺失不会清空已安装的规则。需要撤销整组时发布 `rules: []`。

大规则集不应由独立包自动覆盖 VPN 客户端的完整规则。独立包只管理自己的入口和目标服务规则，Clash Verge 扩展也只在原规则前加入明确的 AI 和下载例外。
