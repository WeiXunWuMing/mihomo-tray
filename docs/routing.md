# 规则检查结果

当前模板按以下顺序组织规则。

1. 静态下载域名例外
2. Steam 直连（R14 起仅在本机启用时生效）
3. `RULE-SET,download`
4. `RULE-SET,download-extra`
5. `RULE-SET,game-download`
6. 手动更新的 ISP、住宅、AI 域名规则集（依次匹配）
7. 21 个 AI 服务域名
8. 原有通用规则
9. 最终兜底

## Steam 直连

在「规则与分组」勾选或取消「Steam 直连」，检查更新，确认后再应用。默认关闭，不拉取 Steam 文件。启用后，每次检查都会比对 [steam.yaml](../Windows/rules/steam.yaml) 的 `rules` 列表。内核校验通过后直接写入本机 `private/config.yaml` 的 `rules`，排在通用下载规则集前。仅作用于交给内核的匹配域名，不修改 Windows 例外、游戏加速器或 TUN。

维护时保留第一行 `GEOSITE,steam,DIRECT`，其后只接受 [routes.cjs](../Windows/tools/routes.cjs) 限定的 Steam 相关域名及精确 CDN 主机，出口固定为 DIRECT，总计最多 128 条。以后调整该文件即可更新名单。内置 GEOSITE 分类使用本地 geosite.dat，规则更新不替换数据库。不要在这里放入任何私人配置。

本机 `x-kit-steam` 保存托管区段摘要。若手改该区段，同步会停止并保留本地内容。需要完全手动管理时先取消勾选并应用，再添加自己的规则。若已有手写的 `GEOSITE,steam,DIRECT`，可继续手动维护，或先移除该行再启用同步。

## 下载与二跳

下载流量默认走 `📥 下载节点`。手动更新只接收公开仓库 `Windows/rules/` 下的三份下载列表和域名规则文件。域名文件 `isp.yaml`、`residential.yaml`、`ai.yaml` 分别指向 `ISP`、`住宅`、`🤖 AI 链路`。每条 `DOMAIN` 或 `DOMAIN-SUFFIX` 后必须紧跟同条件的 `REJECT`。例如 `isp.yaml` 可以写成

```yaml
rules:
  - DOMAIN-SUFFIX,ippure.com,ISP
  - DOMAIN-SUFFIX,ippure.com,REJECT
```

面板将条件保存为本地配置中的 `kit-isp`、`kit-residential` 和 `kit-ai` 内联规则集。指定出口的域名独立于 AI 组选择，移除出口时保留拒绝保护。住宅和 AI 文件可暂不发布，远端文件缺失不会清空已安装的规则。需要撤销整组时发布 `rules: []`。

大规则集不应由独立包自动覆盖 VPN 客户端的完整规则。独立包只管理自己的入口和目标服务规则，Clash Verge 扩展也只在原规则前加入明确的 AI 和下载例外。
