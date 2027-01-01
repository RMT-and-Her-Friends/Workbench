# Workbench 仓库协作规则

## 领域文档

- 先读[领域索引](GLOSSARY-MAP.md)，再查[全局决策](docs/adr/)及相关领域的术语表和架构决策（ADR）。跨领域契约同时查提供方与消费方，跨领域决策写入 `docs/adr/`。
- [平台](docs/domain/platform/)负责宿主与插件生命周期。[宏](docs/domain/macro/)涵盖编辑器和宏服务。辅助功能按[全局决策 0005](docs/adr/0005-business-assistance-and-adapters.md)围绕具体自动化任务设计。
- 工单、设计、假设和测试名称沿用领域术语，同名异义时注明领域。先核对已有用法，确需新增术语时用 `domain-modeling` 维护术语表和索引。缺少文档时继续工作，首次记录时再创建文件或 ADR 目录。
- 提案与已有 ADR 冲突时，注明决策编号、冲突点和重新讨论的理由。

## Code Review Rules

- 审查本仓库的 PR 时，使用简体中文撰写审查摘要、问题标题与说明、行内评论和修复建议。代码标识符、文件路径、命令和引用的报错保留原文。

## GitHub 工单

工单和规格存放在 `RMT-and-Her-Friends/Workbench` 的 GitHub Issues，使用 `gh` 管理。每次会话首次创建工单前，用 `gh repo view --json nameWithOwner` 核对仓库。不一致时先向用户确认。外部 PR 不进入需求分诊，遇到裸编号先用 `gh pr view <编号>` 判断类型。

- 分诊角色与标签同名。`needs-triage` 等待评估，`needs-info` 等待补充信息，`ready-for-agent` 可由代理独立实现，`ready-for-human` 需要人工实现，`wontfix` 不计划处理。
- 创建子工单用 `--parent`，声明阻塞关系用 `--blocked-by`。已有工单用 `gh issue edit` 的 `--add-sub-issue` 或 `--add-blocked-by`。原生关系不可用时，在子工单正文开头写 `Part of #<父编号>` 和适用的 `Blocked by: #<编号>`。全部阻塞项关闭后才解除阻塞。
- 关闭工单前先用 `gh issue comment` 单独留言，再执行 `gh issue close`。

### Wayfinder 任务地图

用 `wayfinder:map` 工单记录笔记、决策和待解问题。子工单按类型使用 `wayfinder:research`、`wayfinder:prototype`、`wayfinder:grilling` 或 `wayfinder:task`。无法关联时在地图正文维护任务列表。

按地图顺序选择首个未关闭、无人认领且没有未解决阻塞项的子工单，用 `gh issue edit <编号> --add-assignee @me` 认领。完成并关闭后，把结论和链接补回地图。
