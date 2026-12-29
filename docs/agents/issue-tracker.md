# GitHub Issues

工单和规格存放在 `RMT-and-Her-Friends/Workbench`，通过 `gh` 操作。每次会话首次创建工单前，用 `gh repo view --json nameWithOwner` 核对目标。若不一致，先向用户确认。

## 工单操作

- 发布规格或工单用 `gh issue create --title "标题" --body-file <文件>`。
- 读取工单用 `gh issue view <编号> --json number,title,body,labels,comments`。
- 查询待办用 `gh issue list --state open --json number,title,body,labels,comments`，按需加 `--label`。
- 创建子工单时加 `--parent <父编号>`。已有工单用 `gh issue edit <父编号> --add-sub-issue <子编号>` 关联。
- 创建时加 `--blocked-by <编号列表>`，或用 `gh issue edit <被阻塞编号> --add-blocked-by <阻塞编号>`。用 `gh api repos/{owner}/{repo}/issues/<编号> --jq .issue_dependencies_summary.blocked_by` 查询未关闭的阻塞项数量。
- 原生关系不可用时，在子工单正文开头写 `Part of #<父编号>` 和适用的 `Blocked by: #<编号>`。全部阻塞项关闭后才解除阻塞。
- 用 `gh issue edit <编号> --add-label <标签>` 添加标签，移除时换用 `--remove-label`。
- 用 `gh issue comment <编号> --body "说明"` 留言。关闭前先单独留言，再执行 `gh issue close <编号>`。

## Pull requests as a triage surface

**PRs as a request surface: no.**

外部 PR 不进入需求分诊队列。遇到裸编号，先用 `gh pr view <编号>` 判断是否为 PR，再按需读取 Issue。

## Wayfinder

用标有 `wayfinder:map` 的工单记录笔记、已有决策和待解问题。子工单按类型使用 `wayfinder:research`、`wayfinder:prototype`、`wayfinder:grilling` 或 `wayfinder:task`。无法关联子工单时，在地图正文维护任务列表。

按地图顺序选择首个未关闭、无人认领且无未解决阻塞项的子工单。认领用 `gh issue edit <编号> --add-assignee @me`。完成后先留言，再关闭，并把结论和链接补回地图。
