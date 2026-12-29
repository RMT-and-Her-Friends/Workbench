# 服务插件 SDK

服务插件通过标准输入输出与宿主交换逐行 JSON。界面通过服务名和接口主版本调用它。安装包名可以与服务名不同。预装和单独安装的服务使用相同的入口、权限和任务控制协议。

## 替换现有服务

在插件中心停用旧提供方，再安装、核对权限并启用新提供方。同一服务名或任务来源只能有一个启用的提供方。服务进程使用当前系统用户权限运行，宿主的权限检查只约束平台提供的接口。请只启用可信的程序。

若要沿用原界面，按[宏服务清单](../packs/macro-service/plugin.json)或 [AI 服务清单](../packs/ai-service/plugin.json)实现相同的接口主版本、方法、事件与权限约定。原界面按 `macro` 或 `ai` 发现服务。要继续管理原数据，还需兼容相应的存储格式，替换前请做好备份。服务可以另取包名和程序名，无需登记到工作台源码。`packs/services.json` 仅列出随工作台分发的服务。

## 写一个可停止的计时服务

把 `plugin.json`、`server.mjs` 和 [service.mjs](../sdk/service.mjs) 放在同一个目录。将这三个文件直接打成 ZIP，再从插件中心安装并启用。只需使用 Node.js 自带模块。

`plugin.json` 声明包名、服务名、任务来源和权限。

```json
{
  "$schema": "https://agent-plugins.org/schemas/1.1.0/plugin.schema.json",
  "name": "sample-timer",
  "version": "1.0.0",
  "displayName": "计时服务",
  "extensions": {
    "local.rmt.workbench": {
      "requires": {
        "runtime": { "node": ">=22" },
        "capabilities": ["services.capabilities.v1", "tasks.v1"]
      },
      "runtimeService": {
        "api": 1,
        "script": "server.mjs",
        "provides": { "timer": 1 },
        "taskSource": "timer",
        "permissions": ["journal.write"],
        "contract": {
          "requires": ["timer.start"],
          "operations": { "start": { "write": true } }
        }
      }
    }
  }
}
```

`server.mjs` 在连接就绪后按请求创建计时器。每次运行各自持有停止回调，两个同名任务互不影响。

```js
import {serve} from './service.mjs'

await serve('timer', 1, ctx => {
  const timers = new Set()
  ctx.register('start', ({seconds}) => {
    if (!Number.isInteger(seconds) || seconds < 1 || seconds > 3600) {
      throw Error('时长应为 1 至 3600 秒')
    }
    const task = ctx.tasks.start({
      name: '倒计时',
      stage: '等待结束',
      stop() {
        clearTimeout(timer)
        timers.delete(timer)
      }
    })
    const timer = setTimeout(() => {
      timers.delete(timer)
      task.finish('success', '计时完成')
      ctx.emit('elapsed', {id: task.id})
    }, seconds * 1000)
    timers.add(timer)
    ctx.log('info', '已启动计时器', {trace: task.id})
    return {id: task.id}
  })
  ctx.onDispose(() => {
    for (const timer of timers) clearTimeout(timer)
  })
})
```

在调用方的 `frontend` 添加以下字段。可选依赖可将 `requiresServices` 改为 `uses`。

```json
{
  "requiresServices": { "timer": 1 },
  "servicePermissions": { "timer": ["timer.start"] }
}
```

在界面插件的 `activate(ctx)` 内给按钮绑定回调。

```js
const timer = await ctx.services.discover('timer', 1)
if (!timer) return ctx.notify('请先启用计时服务')
timer.on('elapsed', ({id}) => ctx.notify('计时完成 ' + id))
button.onclick = async () => {
  const {id} = await timer.call('start', {seconds: 30})
  ctx.notify('已启动 ' + id)
}
```

同一服务名只允许一个提供方处于启用状态。`taskSource` 也必须唯一。更换服务时先停用原提供方，再启用替代插件。替代插件须实现调用方所依赖的方法、事件和数据格式。查看[宏服务](../packs/macro-service/plugin.json)与 [AI 服务](../packs/ai-service/plugin.json)的真实清单。

## 让任意插件调用模型

AI 服务 1.5.0 起提供通用的单次文本生成。插件决定发哪些数据、让模型生成什么以及如何校验和使用结果。例如，表格插件可以生成公式，插件开发助手可以生成源码。增加新用途无需在 AI 服务或工作台登记场景。要生成文件，由调用方把返回的文本或结构化数据转换为相应格式。

在调用方的 `frontend` 中声明可选依赖。保持其他功能在未安装 AI 服务时可用。

```json
{
  "uses": { "ai": 1 },
  "servicePermissions": { "ai": ["model.assistance"] }
}
```

下面的示例在用户发起操作时读取模型设置，通过调用方自己的界面展示目标和待发送内容，再将结果作为草稿交给调用方。每次调用都生成新的请求 ID。

```js
async function generate(ctx, prompt, confirmSend, stopButton) {
  const ai = await ctx.services.discover('ai', 1)
  if (!ai) throw Error('请先启用 AI 服务。')
  const {base, model} = await ai.call('assistance', {})
  if (!model) throw Error('请先配置模型。')
  if (!await confirmSend({base, model, prompt})) return
  const id = crypto.randomUUID()
  const stop = () => ai.call('cancelComplete', {id}).catch(() => ctx.notify('未确认停止'))
  stopButton.addEventListener('click', stop, {once:true})
  try {
    const {text} = await ai.call('complete', {id, base, model, prompt}, {timeout:615000})
    return text
  } finally {
    stopButton.removeEventListener('click', stop)
  }
}
```

- 服务接口主版本仍是 1。旧版服务也能被发现，请处理 `assistance` 调用失败并提示升级。该操作只返回已配置的地址和模型名。发送前服务再次核对两者，设置变化时需要重新确认。
- `complete` 接收一条非空文本，UTF-8 上限 400 KiB，同时最多 4 个单次生成请求。请求不附带对话历史、技能或工具，不写入聊天记录。服务将正文发给所选模型。不要发送密钥或用户未选择的敏感内容。
- `cancelComplete` 只取消指定 ID。停止等待接口响应不会自动停止模型请求。结构化结果由调用方解析、校验和展示，执行或写入前由用户决定。

## 选择入口与授权

`runtimeService` 的 `provides` 只声明一个服务名和正整数主版本。`runtime` 用于宿主生命周期消息。入口二选一。

| 入口 | 约定 |
| --- | --- |
| `script` | 使用 `server.mjs`，在 `requires.runtime.node` 声明 Node.js 版本 |
| `executable` | 指向插件内 `bin/` 下的单个程序，例如 Windows 使用 `bin/timer.exe`。宿主以 `--serve` 启动它，文件名无需与包名相同 |

`runtimeService.permissions` 决定服务可获得哪些宿主资源。`contract.requires` 和调用方的 `frontend.servicePermissions` 决定哪些界面能调用它。请按需声明。服务进程具备当前系统用户的权限，仅安装可信来源的程序。

| 服务权限 | 可用能力 |
| --- | --- |
| `data.root` | `ctx.root` 返回工作台数据根目录。需要与旧版本共享数据时保留原存储格式 |
| `window.session` | `ctx.windowSession` 提供本次窗口会话标识 |
| `journal.write` | `ctx.log(level, message, {trace, scope, detail})` 写入日志，等级为 `error`、`warn`、`info` 或 `debug` |
| `tools.catalog` | `await ctx.tools.snapshot()` 读取目录，`await ctx.tools.skill(command)` 只读取允许手动调用的技能正文，命令示例为 `/plugin:name`。需要 `services.skills.v1`，正文的使用和消息格式由调用方决定 |
| `tools.remember` | 在支持保存授权的工具上提供 `await tool.remember()`，仅在用户确认后调用 |
| `service.environment` | 配合 `services.environment.v1` 和 `runtimeService.environment` 名称数组，仅读取宿主允许且用户同意的变量。可能含密钥，禁止将值写入日志或事件 |

`contract.operations` 以方法名为键，可覆盖 `requires`，标注 `write` 或配置 `timeout`，单位为毫秒。默认 30000，范围 100 至 1800000。`approval` 可声明宿主检查的决定、授权或导入，`picker` 可使用系统文件或图片选择器，`runAuthority` 指向负责核实运行归属的服务。具体字段见[清单校验](../src/plugins/service.rs)。

## 任务和生命周期

- `serve(name, version, activate)` 先检查握手。`activate` 只做注册与本地初始化。宿主收到就绪消息后才会处理平台调用。在服务方法或后台回调里调用工具、创建任务及写日志。
- `ctx.register(method, (params, {signal, owner, emit}) => ...)` 注册方法。`signal` 对应该次请求，`owner` 来自宿主对运行归属的查询。在请求中用 `emit(topic, data)`，后台工作用 `ctx.emit(topic, data)`。SDK 自动加上服务名前缀。
- 声明 `taskSource` 后，用 `ctx.tasks.start({name, kind, stage, step, stop, pause, resume})` 创建任务，默认生成运行 ID。若调用方已分配唯一运行 ID，可传 `id`。`task.update({stage, step, state})` 上报进度。未知总量时只传真实阶段。`task.finish('success' | 'error' | 'stopped', result)` 提交实际结果。
- 停止回调完成后才会标记已停止。停止异步操作时，回调应等待执行器确认。若等待期间任务已经自然完成，保留完成结果。暂停和继续需成对提供。`ctx.tasks.activity({name, state: 'skipped', result})` 可记录跳过的触发。
- `ctx.on('background', fn)` 接收后台初始化请求。需声明 `background: true`。没有工作区接管初始化时，宿主可启动后台服务。`ctx.on('hide', fn)` 在工作台隐藏时处理后台服务的临时资源。`ctx.on('idle', fn)` 可额外检查是否允许停用，返回布尔值。
- `ctx.on('owner', ({runId}) => ...)` 为运行返回归属标识，未知时返回 `null`。`ctx.signal` 在服务关闭或连接中断时触发。用 `ctx.onDispose(fn)` 或从 `activate` 返回清理函数。及时保存重要修改，进程退出时的清理时间有限。

## 工具与快捷键

服务自定义工具集名称。通过 `contract.toolSets` 将自定义名称映射到 `interactive`、`automation`、`recording` 或 `monitor`。例如声明 `"toolSets": {"actions": "interactive"}` 后，可在方法中读取一批工具。调用工具前应检查定义、参数与用户授权。下例假定 `chooseApprovedTool` 会完成这些检查。

```js
const batch = await ctx.tools.entries('actions')
try {
  const tool = await chooseApprovedTool(batch.tools)
  if (!tool) throw Error('未选择已授权的工具')
  return await tool.invoke(args, {signal})
} finally {
  batch.release()
}
```

可选的 `contract.policySources` 按授权域提供 `label`、`title`、`help` 等说明。工具集映射与授权仍由宿主检查。Rust 服务使用 `Registry::tools(alias)`、`monitored_tools(alias, node, monitor)` 和 `skill(command)`。

每个工具有 `spec` 和 `invoke`。需要监控时，调用 `ctx.tools.entries(mode, {monitor: node})`。调用选项可包含 `trace`、`scope`、`selector` 和 `beforeClick(signal)`。宿主要求再次校验时，回调应返回最新校验字符串，校验失败则抛错。工具失败时查看异常的 `cause`，执行结果未知时勿自动重试写操作。工具只对当前服务连接和当前批次有效。

设置 `contract.shortcuts: true` 后，使用 `await ctx.shortcuts.register(key)` 注册快捷键，`held(key)` 查询已注册的键，`drain()` 读取按键与时间戳，`unregister(key)` 释放。`Ctrl+Alt+End` 是急停键。先通过 `ctx.on('emergency', fn)` 注册急停处理，再调用 `await ctx.shortcuts.arm()`。用完调用 `await ctx.shortcuts.release()`。

## 原生服务协议

其他语言同样可按每行一个 UTF-8 JSON 对象通信。标准输出只写协议消息，诊断写标准错误。参考 [Rust 连接代码](../sdk/native/mod.rs)、[工具代理](../sdk/native/mcp.rs) 和 [Node.js 协议测试](../conformance/service-sdk.test.mjs)。

| 消息 | 处理方式 |
| --- | --- |
| 宿主握手 | 读取 `api`、`service`、`version`、`permissions` 和按声明提供的 `taskSource`、`root`、`window`。核对后发送 `{"op":"ready","api":1,"service":"timer"}` |
| 调用 | 读取 `id`、`method`（如 `timer.start`）、`params` 和可选 `owner`。回复 `{"id":1,"value":...}` 或 `{"id":1,"error":{"code":"service","detail":"..."}}` |
| 服务事件 | 发送 `{"event":"timer.elapsed","data":...}`。事件名以服务名及点号开头 |
| 原生任务 | 发送 `{"op":"task","start":true,"id":"…","name":"倒计时","kind":"服务任务","state":"running","canStop":true}`。之后按同一 ID 上报阶段或终态，省略 `start`。宿主按声明绑定来源和连接 |
| 控制与取消 | `{"control":"stop","run":"…"}` 针对一次运行。`{"cancel":1}` 针对调用 ID。两者分开处理 |
| 宿主代理 | 服务通过 `op` 和连接内唯一的 `rpc` 请求平台能力。宿主返回相同 `rpc` 与 `result` 或 `error`。`rpc` 和方法请求的 `id` 分开管理 |
| 生命周期 | 处理 `runtime.background`、`runtime.hide`、`runtime.idle`、`runtime.owner` 请求。收到 `{"shutdown":true}` 或输入流关闭后释放资源并退出 |

0.9.6 的新服务使用通用的 `skill` 请求。旧版已安装服务的 `expand` 请求与 `model.environment` 授权仅用于延续旧协议。新服务在清单显式列出需要的变量，宿主目前接受 `RMT_AI_BASE_URL`、`RMT_AI_MODEL` 和 `RMT_AI_API_KEY` 的非空子集。

Rust 服务可通过 `connect_service(name, version)` 获取可选上下文字段。需要根目录的 v1 服务可直接使用 `connect(name)`。`listen_with_cancel(dispatch, cancel)` 将请求取消交给单独的回调，运行控制仍由 `dispatch` 按运行 ID 路由。回调内不要阻塞读取线程等待宿主回复。
