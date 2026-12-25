# RMT 宏（独立业务扩展）

宏是工作台上的**实际业务产品**，不是工作台内置功能，也不是示例工程。工作台的 `src/`、`ui/`、`resources/`、`sdk/` 不包含任何宏字段、宏逻辑或特殊分支；工作台只提供通用的扩展点、命令、权限、界面机制、草稿/修订与任务协议。

## 包与边界

| 包 | 类型 | 职责 |
| --- | --- | --- |
| `rmt.macro` | 领域/宿主扩展 | 宏数据模型、步骤编排、可取消的后台任务、私有存储、宏工作区界面、定义 `rmt.macro.actions` 扩展点 |
| `rmt.macro.basic` | 动作贡献扩展 | 提供 5 个真实文本动作，通过 `contributes` 向 `rmt.macro.actions` 贡献，并用命令执行实际逻辑 |

依赖方向固定为：

```text
rmt.macro.basic ──contributes/command──▶ rmt.macro.actions
                                           ▲ 定义方：rmt.macro
rmt.macro 执行器 ──points.list / command.execute──▶ 动作命令
```

`rmt.macro.basic` 可以单独禁用或卸载；宏仍然可以打开、编辑、保存，已有步骤会明确显示“动作不可用”，试运行会得到结构化的 `actionUnavailable` 失败。两者都不引用工作台内部代码，只使用 `@rmt/workbench-sdk`、`@rmt/workbench-ui` 与公开协议。

构建产物位于 `dist/extensions/rmt.macro/`、`dist/extensions/rmt.macro.basic/`，对应的可安装归档为 `dist/packages/rmt.macro.rmtpkg` 与 `dist/packages/rmt.macro.basic.rmtpkg`。两者与任何第三方扩展一样都是 `.rmtpkg`（ZIP 容器），官方身份不带来特殊安装通道。

## 宏领域契约

### 扩展点

`rmt.macro` 在清单中声明：

```json
{
  "extensionPoints": [
    { "id": "rmt.macro.actions", "version": "1.0.0", "schema": "schema/action.json" }
  ]
}
```

贡献条目必须满足 `schema/action.json`：`id`、`titleKey`、`command` 必填，可选 `order`，不允许额外字段。

动作命令的调用契约：

```ts
// 输入参数
{ input: string, config: object } // config 原样透传，当前界面不编辑
// 返回值
{ output: string }
```

宏执行器按步骤顺序调用贡献方的公开命令，并把每一步的输出作为下一步输入。`config` 是保留的扩展字段，后续动作可以按自己的命令契约使用。

`rmt.macro.basic` 贡献的动作：

| 动作标题 | 贡献条目 ID | 命令 |
| --- | --- | --- |
| 转为大写 | `rmt.macro.basic.action.uppercase` | `rmt.macro.basic.uppercase` |
| 转为小写 | `rmt.macro.basic.action.lowercase` | `rmt.macro.basic.lowercase` |
| 去除首尾空白 | `rmt.macro.basic.action.trim` | `rmt.macro.basic.trim` |
| 合并连续空白 | `rmt.macro.basic.action.collapse` | `rmt.macro.basic.collapse` |
| 反转字符顺序 | `rmt.macro.basic.action.reverse` | `rmt.macro.basic.reverse` |

动作命令声明了通用的 `"hidden": true`，不会出现在命令面板或快捷键设置中，但仍可由宏执行器通过扩展点贡献的命令调用。

### 宏命令

所有内部宏命令均声明 `hidden: true`，不进入工作台命令面板；界面通过 `api.command` 调用，工作台协议只要求命令存在，`hidden` 仅控制展示。

| 命令 ID | 参数与语义 |
| --- | --- |
| `rmt.macro.snapshot` | 返回完整模型：`{ version: 2, macros: [{ id, revision, name, description, steps }], actions, invalid, canPersist }` |
| `rmt.macro.save` | `{ macro: { id?, name, description, steps }, expectedRevision? }`。新建时不带 `id`；更新必须带 `id` 与当前 `expectedRevision`，否则返回 `revisionConflict`。成功返回 `{ macro, macros, canPersist }`，其中 `revision` 加一，并向所有已挂载界面广播状态。 |
| `rmt.macro.delete` | `{ id, expectedRevision }`。成功返回 `{ macros, deletedId }`；版本不一致返回 `revisionConflict`。 |
| `rmt.macro.run` | `{ steps, input, name? }` 或 `{ macroId, input, name? }`。先通过宿主登记任务，然后立即返回 `{ taskId, runId, state: "running", total }`；后台逐步执行，通过广播报告进度与终态。 |
| `rmt.macro.cancel` | `{ runId }`。请求协作取消；返回 `{ cancelled: boolean }`。当前动作结束后停止后续步骤，最终以 `cancelled` 结束。 |

宏模型：`{ id?, name, description, steps: [{ actionId, config? }] }`。当前限制为最多 64 个宏、32 步、名称 80 字符、说明 500 字符；私有存储自身限制序列化状态为 200 KiB。存储 schema 为版本 2；读取到旧版本 1 数据时为其分配 `revision: 1`，下一次保存写回版本 2。

### 草稿、关闭保存与多窗口

界面使用 `@rmt/workbench-ui` 的 `DraftSession`：

- 每次编辑立即通过 `api.snapshot({ v: 1, draft: { id, revision, name, description, steps } }, dirty)` 报告草稿；工作台关闭标签、窗口或正常退出时统一弹出保存/放弃/取消确认。
- 用户选择保存关闭时，工作台调用后端 `surface.save`，`params.data` 即上述快照。后端校验并保存成功后才允许关页；旧修订号等失败保持页面和草稿打开。
- 成功保存/删除后，后端通过 `surface.broadcast({ kind: "state", macros, origin, change }, "rmt.macro.workspace")` 通知所有窗口；动作目录变化通过 `{ kind: "catalog", actions, invalid }` 通知。
- 另一个窗口保存时，干净窗口自动加载新版本；脏草稿不会被覆盖，而是显示冲突条：可“重新加载最新版本”“覆盖并保存”（二次确认）或“另存为新宏”。被远端删除的脏草稿可“另存为新宏”或放弃。
- 支持撤销/重做（`Ctrl+Z`、`Ctrl+Y` / `Ctrl+Shift+Z`）、`Ctrl+S` 保存、`Ctrl+Enter` 运行；切换宏/新建/还原/删除都有产品内确认，不再用“先保存再切换”的错误状态拒绝操作。
- 后台任务期间运行输入锁定，显示当前步骤、进度条、已取消/失败原因；取消按钮请求协作取消并等待后台终态；结果未知状态有明确提示。

### 运行任务事件

`rmt.macro.run` 通过 `surface.broadcast` 发送：

```json
{ "kind": "run", "runId": "run-…", "state": "running", "stepIndex": 0, "total": 4, "actionId": "…", "completed": 0 }
```

终态为 `completed`（带 `ok, output, steps`）、`failed`（带 `code, detail, actionId, step, steps`）或 `cancelled`（带 `completed, total`）。中间还有 `cancelling`。进度同时通过 `ctx.progress` 上报给工作台任务面板。只有已登记的运行任务才执行动作；`task.accept` 被拒绝时不会产生动作副作用。

## 安装与使用

环境：Windows x64、Rust 1.92+、Node.js 20+。

```sh
npm install
npm run release:macro     # 类型检查、构建 UI/后台、Lexe 编译、workbench-pack 生成 .rmtpkg
cargo build --locked
cargo run --locked
```

在工作台：

1. 在左侧「扩展」安装 `dist/packages/rmt.macro.basic.rmtpkg` 与 `dist/packages/rmt.macro.rmtpkg`。
2. 启用 `rmt.macro` 并勾选「读写扩展私有存储」授权。
3. 启用 `rmt.macro.basic`；没有它时宏仍可打开编辑，动作不可用会明确显示并阻止运行。
4. 打开命令面板搜索「宏」进入工作区：填写名称/说明，添加步骤，调整顺序或复制/删除步骤，在右侧输入文本运行；编辑后保存。
5. 关闭后重新打开工作台，宏会从私有存储恢复；启用/禁用动作扩展时，已打开的宏页面收到目录广播并刷新动作选项。

若只验证静态构建，`npm test` 运行 TS 后台 SDK（9 项）、UI 草稿 SDK（7 项）、宏扩展（12 项，含工作台核心无宏业务检查）；`cargo test --locked --workspace` 含 `.rmtpkg` 与隐藏命令校验。

## 真实宿主端到端验证

```sh
npm run build:macro
npm run pack:macro
cargo build --locked
npm run test:macro:e2e   # 同时构建仅测试用的 conformance 夹具（含慢速测试动作）
```

真实 Workbench 调试构建使用独立临时数据目录，通过 WebView2 调试协议验证：

- 安装两个宏 `.rmtpkg` 与测试用 conformance 夹具（仅用于提供一个可取消的慢速测试动作，不属于产品功能）；启用、授权、动作目录广播；
- 隐藏的动作命令与内部宏命令不进入命令面板；
- 新建/编辑/添加 4 个动作/试运行/保存，撤销重做回到已保存基线；
- 切换/新建时未保存确认（取消/保存），关闭标签时取消/放弃/保存；
- 双窗口：干净窗口自动接收保存广播；脏窗口冲突提示；关闭保存遇修订冲突时页面与草稿保持打开；显式覆盖保存；远端删除后另存为新宏；
- 慢速动作运行期间显示步骤进度，点击取消后不会进入下一步，随后完整重跑成功；
- 优雅退出、重启同一数据目录后，救援副本与慢速宏仍存在，贡献动作仍可运行。

测试会在 `dist/screenshots/macro-workbench.png` 留下界面截图。仅 Windows 可运行；macOS/Linux 暂无实机验收。

## 新增一个宏动作

1. 新建独立扩展包（或在 `rmt.macro.basic` 内增加一项）：清单声明 `hidden: true` 命令，并在 `contributes` 中向 `rmt.macro.actions` 提交条目；补齐中英文 `titleKey`。
2. 用 `@rmt/workbench-sdk` 的 `new Extension().command(id, handler)` 实现 `{ input, config } → { output }`。
3. 复用 `extensions/macro/build.mjs` 的构建方式生成单文件后台与 `.rmtpkg`。
4. 安装并启用该扩展；`rmt.macro` 后端收到 `registry.changed` 后会通过 `ctx.broadcast` 推送新动作目录。

## 当前限制

- 仅 Windows x86_64 打包与验收；其他平台的自定义界面由工作台禁用。
- 动作命令仍是单次请求内的同步调用，受工作台单次调用超时（当前 4 秒）约束；宏运行本身是任务，取消会在当前动作结束后生效，不会强杀正在执行的同步动作。动作级任务协议（动作自己返回任务句柄/进度）尚未实现。
- 界面中的动作 `config` 仍未编辑，只透传已有配置。
- 存储授权被拒绝时页面提示只能编辑和试运行，无法保存/删除。
- 仍只有线性步骤：没有变量、条件分支、循环、并行、重试、触发器等更完整语义；撤销/重做只覆盖当前宏草稿，不做跨会话撤销栈。
- 两个后台各约 20 MiB（Lexe 内置 QuickJS 运行时）；相比 Rust 原生后台体积更大，但避免把约 150 MiB 的 Bun/Node 运行时塞进每个扩展。
