# Workbench 仓库协作规则

设计或调整界面前，先打开[工作台交互原型](docs/prototype/index.html)，对照相关页面的布局、控件和交互。功能范围以[首期产品规格](docs/首期桌面自动化产品规格.md)和用户最新要求为准。

## 项目文档

从[文档索引](docs/README.md)查阅产品规格、技术架构与验收记录。工单、设计和测试沿用产品规格中的术语。架构决策写入 [docs/adr/](docs/adr/)，变更已有决策时说明冲突和原因。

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
