# 规则检查结果

当前模板按以下顺序组织规则。

1. 静态下载域名例外
2. `RULE-SET,download`
3. `RULE-SET,download-extra`
4. `RULE-SET,game-download`
5. 手动更新的 ISP、住宅、AI 域名规则集（依次匹配）
6. 21 个 AI 服务域名
7. 原有通用规则
8. 最终兜底

下载流量默认走 `📥 下载节点`。手动更新只接收公开仓库 `Windows/rules/` 下的三份下载列表和域名规则文件。域名文件 `isp.yaml`、`residential.yaml`、`ai.yaml` 分别指向 `ISP`、`住宅`、`🤖 AI 链路`。每条 `DOMAIN` 或 `DOMAIN-SUFFIX` 后必须紧跟同条件的 `REJECT`。例如 `isp.yaml` 可以写成

```yaml
rules:
  - DOMAIN-SUFFIX,ippure.com,ISP
  - DOMAIN-SUFFIX,ippure.com,REJECT
```

面板将条件保存为本地配置中的 `kit-isp`、`kit-residential` 和 `kit-ai` 内联规则集。指定出口的域名独立于 AI 组选择，移除出口时保留拒绝保护。住宅和 AI 文件可暂不发布，远端文件缺失不会清空已安装的规则。需要撤销整组时发布 `rules: []`。

大规则集不应由独立包自动覆盖 VPN 客户端的完整规则。独立包只管理自己的入口和目标服务规则，Clash Verge 扩展也只在原规则前加入明确的 AI 和下载例外。
