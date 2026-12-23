# 流量统计

统计工具 `Windows/tools/stats.cjs` 定期读取 Mihomo 本机控制器的 `/connections`。它优先使用 `metadata.host`，缺少有效域名时再检查 `metadata.sniffHost`。两者均通过相同的域名校验，统计按域名累计上传和下载字节数、规则标签、连接数和首次及最近出现时间。

## 使用

- 面板里开启统计后，关闭代理会暂停采样并保留最后一份报告。重新启动代理会开始新一轮统计。若不想自动恢复，在暂停时也可以关闭统计开关。
- 每次采样只保留仍在连接的流量基线和去重记录。报告保留最近出现的 10,000 个域名，超出时先移除最久未出现的记录，面板会显示移除数。被移除的域名下次出现时重新累计。空闲时跳过重复写盘，报告中的采样次数和时间对应上一次保存。
- 管理菜单选择 5，默认每 5 秒采样，持续 5 分钟。
- 一次采样：`tools\node.exe tools\stats.cjs --once`。
- 自定义采样：`tools\node.exe tools\stats.cjs --interval 10 --duration 1800`。
- 报告：`reports\traffic-stats.json`。

规则为空、MATCH、UNKNOWN 或 UNMATCHED 的连接会进入 `unmatched` 清单。该清单只用于人工审核，工具不会修改 config.yaml、规则文件或订阅内容。

出于隐私和安全，工具不保存完整 URL、请求头、Cookie、正文、IP 字面量或代理凭据，只允许访问 127.0.0.1、localhost、::1 的 Mihomo 控制器。首次采样只建立字节数基线，后续采样才累计增量。短生命周期连接可能在采样间隔之间结束，因此统计是观测值，不是网卡级精确计费。
