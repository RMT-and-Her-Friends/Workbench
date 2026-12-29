# 服务插件 SDK

服务插件通过标准输入输出与宿主交换逐行 JSON。界面通过服务名和接口主版本调用它。安装包名可以与服务名不同。预装和单独安装的服务使用相同的入口、权限和任务控制协议。

## 替换现有服务

在插件中心停用旧提供方，再安装、核对权限并启用新提供方。同一服务名或任务来源只能有一个启用的提供方。服务进程使用当前系统用户权限运行，宿主的权限检查只约束平台提供的接口。请只启用可信的程序。

若要沿用原界面，按[宏服务清单](../packs/macro-service/plugin.json)或 [AI 服务清单](../packs/ai-service/plugin.json)实现相同的接口主版本、方法、事件与权限约定。原界面按 `macro` 或 `ai` 发现服务。要继续管理原数据，还需兼容相应的存储格式，替换前请做好备份。服务可以另取包名和程序名，无需登记到工作台源码。`packs/services.json` 仅列出随工作台分发的服务。

## 按调用方发现能力

依赖下列方法清单的界面应在 `requires.capabilities` 中声明 `services.operations.v1`。必需服务写入 `frontend.requiresServices`，可选服务写入 `frontend.uses`。两者都要单独声明 `frontend.servicePermissions`。缺少必需服务时先等待，缺少可选服务时保留工作区并禁用相关操作。

`await ctx.services.discover(id, version)` 返回绑定到当前提供方的句柄。找不到唯一、版本匹配的可用提供方时返回 `undefined`。只读数组 `operations` 仅包含提供方在 `contract.operations` 中声明、且当前界面有权限调用的方法名。`supports(name)` 用于决定是否提供某个功能。方法的 `requires` 覆盖服务的默认要求。事件订阅仍使用服务默认权限。旧清单未列出的操作不会自动出现在数组中，直接调用仍按默认权限处理。

宿主在实际派发时再次核对界面、提供方版本和授权。已取得的句柄不会自动指向同名替代服务，旧事件订阅也不会接收新提供方的事件。切换服务后重新发现并订阅。涉及写入或发送数据时，让用户重新核对目标。

### 在激活前检查必需方法

从宿主 0.9.8 起，依赖部分方法的工作区可以声明 `services.requiredOperations.v1`。例如计时器要求调用方有权启动和停止任务时，在 `frontend` 写入下面的字段。方法名必须有效、非空、不重复，服务必须列在 `requiresServices`。服务只实现了同一主版本的其他方法，或权限不足时，宿主仍允许其他工作区独立运行。该工作区在挂载前报告缺少的方法，提供方更换后再检查。

```json
{
  "requiresServices": { "timer": 1 },
  "requiredOperations": { "timer": ["start", "stop"] },
  "servicePermissions": { "timer": ["timer.run"] }
}
```

这个示例适用于同时声明 `start` 和 `stop` 的服务。下节示例通过任务通道停止，只有 `start` 是服务方法。可选依赖继续使用 `uses` 与 `supports()`。声明方法不会扩大授权。运行时派发仍核对调用方、提供方和权限。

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
if (!timer?.supports('start')) return ctx.notify('请检查计时服务和启动权限')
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
  if (!ai || !['assistance', 'complete', 'cancelComplete'].every(k => ai.supports(k))) {
    throw Error('请检查单次生成服务及调用权限。')
  }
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
- `cancelComplete` 只取消指定 ID。当前原生服务也接受调用级取消。仅丢弃 Promise 无法发出取消消息。结构化结果由调用方解析、校验和展示，执行或写入前由用户决定。

[独立实现示例](../packs/examples/independent-model/)只实现上述三个操作，用固定结果演示生成、取消和草稿审阅。它不连接模型，不实现对话或宏辅助接口。完整替代服务还需自行实现所用界面的其余契约。

## 超时、取消与写入结果

`api.call(operation, params, {timeout, signal})` 接受毫秒和 `AbortSignal`。超时优先使用本次调用的值，再取方法声明，缺省 30 秒，范围 100 毫秒至 30 分钟。宿主从接收请求开始计算预算，排队、确认、进程启动和握手都占用预算。SDK 额外留出 500 毫秒接收宿主答复。提供方应把会改变持久状态或启动执行的操作标为 `write: true`。

- `notDispatched` 表示宿主确认未派发。取消已经发出的请求时，服务可通过 `signal` 协作退出。
- `writeUnknown` 表示无法确认写入结果。按业务操作编号查询回执。仍无法核实时先备份本地编辑，再读取已保存版本。禁止自动重放写入。
- 启动请求和已接收的后台任务有不同的寿命。后者通过运行 ID 停止。页面重载或取消一次查询不会代替任务停止命令。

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
- `ctx.on('background', fn)` 接收后台初始化请求。需声明 `background: true`。只有服务的 `contract.initializer` 与工作区的 `frontend.initializesServices` 双方声明一致，且唯一工作区有权限并要求相同主版本时，宿主才会等待工作区。`ctx.on('hide', fn)` 在工作台隐藏时处理后台服务的临时资源。`ctx.on('idle', fn)` 可额外检查是否允许停用，返回布尔值。
- `ctx.on('owner', ({runId}) => ...)` 为运行返回归属标识，未知时返回 `null`。`ctx.signal` 在服务关闭或连接中断时触发。用 `ctx.onDispose(fn)` 或从 `activate` 返回清理函数。及时保存重要修改，进程退出时的清理时间有限。

例如服务声明 `"background": true`，在 `contract` 内写入 `"initializer": "ready"` 和 `"operations": {"ready": {}}`。工作区声明 `"requiresServices": {"timer": 1}` 和 `"initializesServices": {"timer": "ready"}` 并申请操作所需权限。两边都声明宿主能力 `services.initializers.v1`。宿主最多等候 12 秒，只有指定工作区的成功回执能免去后台回调。普通消费者不会推迟启动。工作区声明的必需方法还须出现在该调用方可见的服务方法列表中。服务仍需使初始化幂等，处理回执丢失与延迟到达。

### 进程断线与恢复

- 入队失败和宿主确认尚未派发的失败可延后重试。间隔由 2 秒递增至最多 60 秒。服务不能自行返回 `notDispatched` 来要求宿主重发。已派发但回执不明的启动操作不会在新进程上重放。
- 支持恢复的后台服务声明 `services.resume.v1`、`background: true` 和 `contract.resume: true`。Node.js 服务注册 `ctx.on('resume', fn)`。原生服务实现 `runtime.resume`。该方法只恢复必要状态，不重做启动动作。宿主等待它成功后才接收普通调用。未声明恢复的服务在启动可能已经派发后不自动重启后台任务。
- `services.list` 的 `online` 描述连接，`background` 描述后台状态。取值包括等候工作区 `waiting`、初始化 `starting`、已确认 `ready`、退避 `retry`、恢复中 `resuming`、失败 `failed`、需要人工处理 `manual`。旧进程的回执不能确认新进程的状态。恢复失败时先核对任务结果和日志，再决定是否重新启用。
- 宏服务恢复时读取已保存的宏库，跳过启动宏并保持自动触发暂停。确认草稿、运行记录和触发条件后，使用宏编辑器恢复自动触发。恢复前会复核保存版本，编辑中的草稿或版本冲突会阻止恢复。

### 控制消息的顺序

每个服务连接独立保存急停、停止、请求取消与暂停或继续消息。急停优先，同一任务的停止取代待发的暂停和继续。普通请求队列已满时仍可登记控制消息。标准输入由一个写入线程维护消息边界，当前帧写完后才能发送下一帧。控制已登记不表示任务已经结束。服务必须持续读取输入并尽快处理控制消息，任务终态仍以服务回报为准。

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

如果只需部分工具，申请 `services.toolFilters.v1` 宿主能力和相应的服务资源权限，在 `contract` 内缩小范围。

```json
{
  "toolSets": {
    "stats": {
      "set": "interactive",
      "tools": [{"plugin": "text-utils", "server": "local", "rawName": "text_stats"}]
    }
  }
}
```

`tools` 需包含 1 至 256 个互不重复的三元组。使用插件清单中的服务名和工具原名。宿主先按来源授权和工具清单筛选，再绑定当前定义与实例。`monitor` 共用自动化授权，视图权限不能通过服务别名取得。自定义别名不会产生新的用户授权。启用确认按工具集展示所有别名合并后的申请范围。如果同一工具集的任一别名没有限制清单，确认框会明确提示该范围未限定工具清单。读取完整目录需要另行申请 `tools.catalog`。

## 原生服务协议

其他语言同样可按每行一个 UTF-8 JSON 对象通信。标准输出只写协议消息，诊断写标准错误。参考 [Rust 连接代码](../sdk/native/mod.rs)、[工具代理](../sdk/native/mcp.rs) 和 [Node.js 协议测试](../conformance/service-sdk.test.mjs)。

| 消息 | 处理方式 |
| --- | --- |
| 宿主握手 | 读取 `api`、`service`、`version`、`permissions` 和按声明提供的 `taskSource`、`root`、`window`。核对后发送 `{"op":"ready","api":1,"service":"timer"}` |
| 调用 | 读取 `id`、`method`（如 `timer.start`）、`params` 和可选 `owner`。回复 `{"id":1,"value":...}` 或 `{"id":1,"error":{"code":"service","detail":"..."}}`。无返回数据时显式发送 `value: null`。缺失结果不能确认写入成功，`notDispatched` 仅由宿主判定 |
| 服务事件 | 发送 `{"event":"timer.elapsed","data":...}`。事件名以服务名及点号开头 |
| 原生任务 | 发送 `{"op":"task","start":true,"id":"…","name":"倒计时","kind":"服务任务","state":"running","canStop":true}`。之后按同一 ID 上报阶段或终态，省略 `start`。宿主按声明绑定来源和连接 |
| 控制与取消 | `{"control":"stop","run":"…"}` 针对一次运行。`{"cancel":1}` 针对调用 ID。两者分开处理 |
| 宿主代理 | 服务通过 `op` 和连接内唯一的 `rpc` 请求平台能力。宿主返回相同 `rpc` 与 `result` 或 `error`。`rpc` 和方法请求的 `id` 分开管理 |
| 生命周期 | 处理 `runtime.background`、声明支持时的 `runtime.resume`、`runtime.hide`、`runtime.idle`、`runtime.owner` 请求。收到 `{"shutdown":true}` 或输入流关闭后释放资源并退出 |

0.9.6 的新服务使用通用的 `skill` 请求。旧版已安装服务的 `expand` 请求与 `model.environment` 授权仅用于延续旧协议。新服务在清单显式列出需要的变量，宿主目前接受 `RMT_AI_BASE_URL`、`RMT_AI_MODEL` 和 `RMT_AI_API_KEY` 的非空子集。

Rust 服务可通过 Cargo 路径依赖 [rmt-service-sdk](../sdk/native/Cargo.toml)，无需编译工作台。调用 `connect_service(name, version)` 获取可选上下文字段。需要根目录的 v1 服务可直接使用 `connect(name)`。`listen_with_cancel(dispatch, cancel)` 将请求取消交给单独的回调，运行控制仍由 `dispatch` 按运行 ID 路由。也可以用 `listen_cancellable` 接收每个调用独立的 `Arc<AtomicBool>`。入队时传递标记，处理前和执行耗时操作时检查标记，已接受的长任务使用自己的停止控制。回调内不要阻塞读取线程等待宿主回复。
