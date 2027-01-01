# 服务插件 SDK

服务插件通过标准输入输出与宿主交换逐行 JSON。界面通过服务名和接口主版本调用它。安装包名可以与服务名不同。预装和单独安装的服务使用相同的入口、权限和任务控制协议。

命令行入口见[无界面管理](工作台架构.md#无界面管理)。调试时按[统一测试指南](统一测试指南.md)选择场景，核对第三方实现时使用[独立插件验收指南](独立插件验收指南.md)。

## 从安装到执行

安装、运行和具体调用分别核对。默认发行中的服务安装或升级后也需要用户在本机确认新修订。服务声明的 `background`、平台权限、输入槽名称及内容指纹参与核对，授权前无法取得服务存储和输入。多通道服务由用户逐项勾选。工具策略、工作区可调用的服务范围、导入或任务接管仍按各自规则确认。原生和脚本进程使用当前系统账户的权限，安装前请检查来源。

## 替换现有服务

旧清单未声明 `contract.publisher` 时，同一旧服务名或任务来源只能有一个启用的提供方。在插件中心停用旧提供方，再安装、核对权限并启用新提供方。采用下节的发布者与显式选择后，同一契约可由多个安装同时提供。服务进程使用当前系统用户权限运行，宿主的权限检查只约束平台提供的接口。请只启用可信的程序。

若要沿用原界面，按[宏服务清单](../packs/macro-service/plugin.json)实现相同的接口主版本、方法、事件与权限约定。原界面按 `macro` 发现服务。要继续管理原数据，还需兼容相应的存储格式，替换前请做好备份。服务可以另取包名和程序名，无需登记到工作台源码。`packs/services.json` 仅列出随工作台分发的服务。

## 从独立工具包交付两种实现

用[独立工程](插件开发.md#从同一契约生成服务和消费方)验证 `sample.lab / meter` 主版本 1。工具包中的 `examples/meter.json` 记录服务名、主版本和公开契约。提供方在 `runtimeService.contract` 声明 `read` 和 `meter.read`，消费方通过 `serviceContracts`、`requiresServices`、`requiredOperations` 和 `servicePermissions` 声明依赖。`read({})` 的协议结果为字符串，示例还核对非空读数。

| 实现 | 交付与运行要求 |
| --- | --- |
| 界面消费方 | `service-client` 使用工作台公开的 `ctx.services.discover`，运行端需要工作台和 WebView2，无需单独启动 Node.js。 |
| Node.js 提供方 | `service-provider` 用 `server.mjs` 启动 `main.mjs`，同包携带 `service.mjs` 和许可。另装 Node.js 22+ 并加入 PATH。保留生成的启动器，业务改动写在 `main.mjs`。 |
| Rust、C++ 等原生提供方 | 使用[公开原生协议](#原生服务协议)，把 `runtimeService.script` 改为 `runtimeService.executable`，例如 `bin/meter.exe`。随包准备目标系统所需的运行库或静态链接，自行构建 ZIP。使用解释型语言时由可执行入口准备解释器及依赖。 |

`capabilities` 列出所选工程中的声明候选。`check` 检查清单和入口，宿主在安装、连接时进一步检查权限、契约摘要和实际注册表。`ctx.services.discover('meter', 1)` 返回的句柄应匹配 `publisher`、`contractId`、`version`，并且 `registration` 为 `verified`、`supports('read')` 为真。注册表通过后再调用。按钮提示列出安装修订，只有本次返回非空读数才显示「读取已验证」。这项结果不延续到新修订。

左、右消费方独立绑定，使用完全相同的 `main.js`。停用北侧时，左侧的必需入口撤下，右侧继续读取南侧。插件中心保留「服务提供方」入口。重新启用原安装后可以恢复原选择。即使插件名称和契约主版本都没变，升级后的安装仍需重新选择。若操作需要额外权限，先核对消费方的声明，缺少权限的实现不会列为候选。改绑只影响后续调用，先前的任务仍以原任务 ID 交给原提供方收尾。

## 同一契约的多个实现

宿主 1.2.0 起可按界面插件分别选择提供方。服务和消费方都在各自的 `extensions["local.rmt.workbench"].requires.capabilities` 中声明 `services.bindings.v1`。服务的 `runtimeService` 示例为

```json
{
  "api": 1,
  "script": "server.mjs",
  "provides": { "meter": 1 },
  "contract": {
    "publisher": "sample.lab",
    "contractId": "meter",
    "requires": ["meter.read"],
    "operations": { "read": { "result": { "type": "string" } } },
    "events": { "sample": { "type": "string" } }
  }
}
```

`publisher` 是契约的发布命名空间，使用小写英文、数字、连字符组成的段，点号分隔，段首尾不能用连字符，整串最多 128 字节。它参与注册摘要。不同安装可实现相同的发布者、契约标识及主版本。发布者字符串不能证明安装来源，仍须独立核对实现、行为和权限。宿主不再按服务名跨服务查询运行归属。旧 `runAuthority` 声明仅用于识别旧契约，受影响的方法从发现中排除并拒绝执行。

在消费方的 `frontend` 中合并以下字段，把 `meter` 作为必需服务。只在某项功能中使用时改用 `uses` 并主动处理不可用状态，移除 `requiredOperations` 中对应的条目。

```json
{
  "requiresServices": { "meter": 1 },
  "serviceContracts": { "meter": { "publisher": "sample.lab", "contractId": "meter" } },
  "servicePermissions": { "meter": ["meter.read"] },
  "requiredOperations": { "meter": ["read"] }
}
```

1. 在插件中心分别安装并启用提供方。消费方保持停用，打开它的「服务提供方」，核对候选版本与安装修订。选择后核对宿主弹窗，确认后再启用消费方。缺少绑定时，即使只有一个候选也不会自动使用。
2. 调用 `await ctx.services.discover('meter', 1)`。句柄的 `publisher`、`contractId`、`version` 描述契约，`providerName`、`provider` 分别给出实际包名和安装修订。使用 `await service.on('sample', receive)` 和 `await service.call('read', {})`。缺少必需方法或授权时不得改用同名候选。
3. 界面另有 `tools.catalog` 权限且服务声明了工具集合时，可从句柄只读的 `toolSources` 按用途取得授权来源标识。用它与工具目录中 `policyDomains[].id` 精确匹配。标识不包含授权决定，不得按同名服务猜测、拼接或借用另一个来源。没有对应来源时关闭相关授权操作。
4. 更换提供方前按原连接收尾，停用消费方并显式更改选择。选择保存在 `service-bindings.json`。任一端的安装修订改变时，重新核对后再选。停用、重启、撤销与升级不转移业务数据、工具授权或运行中的任务。

自定义工作台从安装目录的 `serviceRequirements` 读取候选 `choices` 和原选择 `selected`。调用 `services.bind` 时提交 `{consumer, stamp, service, previous, provider}`。前两项为消费方包名和安装修订，`previous` 必须与原选择一致，`provider` 从候选中取 `{plugin, stamp}`。初次绑定用 `previous: null`，解除用 `provider: null`。若需求来自[服务调用其他服务](#服务调用其他服务)，还须原样传递需求中的 `channel`，以区分同包服务和页面的选择。宿主生成确认内容并在提交前重查目录、两端安装和前值。

例如[两个独立工作区](../tests/windows/service-bindings-windows.mjs)各自选择一个 `meter` v1 实现。刷新目录不改变选择，停用左侧实现只影响依赖它的工作区。安装 v2 不会接管 v1 的订阅、任务或待核对的写入。旧清单迁入显式绑定时，两端都要声明契约，由用户重新选择。

[绑定记录](../src/plugins/service/selection.rs)由宿主管理。重启后仍按原修订核对，卸载可留下不可用的旧选择。文件缺失表示未选，格式损坏、版本不支持或路径异常时保留原件。若保存结果不明，先刷新目录比对原选择和双方修订，勿直接重发或手工复制其他安装的记录。

## 同包提供多项服务

下面的 `plugin.json` 和 `server.mjs` 使用同一进程提供两个独立能力。将 [service.mjs](../sdk/service.mjs) 放到同一目录。服务包需声明 `services.channels.v1` 和 `services.bindings.v1`。使用计时、导出等示例名没有额外权限。

```json
{
  "$schema": "https://agent-plugins.org/schemas/1.1.0/plugin.schema.json",
  "name": "sample-instruments",
  "version": "1.0.0",
  "extensions": {
    "local.rmt.workbench": {
      "requires": {
        "runtime": { "node": ">=22" },
        "capabilities": ["services.bindings.v1", "services.channels.v1"]
      },
      "runtimeService": {
        "api": 1,
        "script": "server.mjs",
        "provides": { "measure": 1, "export": 2 },
        "channels": {
          "measure": {
            "contract": {
              "publisher": "sample.lab", "contractId": "measure",
              "requires": ["measure.read"],
              "operations": { "read": { "result": { "type": "integer" } } }
            }
          },
          "export": {
            "contract": {
              "publisher": "sample.lab", "contractId": "export",
              "requires": ["export.read"],
              "operations": { "read": { "result": { "type": "string" } } }
            }
          }
        }
      }
    }
  }
}
```

```js
import {serveChannels} from './service.mjs'
await serveChannels({
  measure: {
    version: 1,
    activate(ctx) {
      let count = 0
      ctx.register('read', () => ++count)
    }
  },
  export: {
    version: 2,
    activate(ctx) {
      ctx.register('read', () => 'CSV')
    }
  }
})
```

在插件中心启用时勾选所需能力。只选 `measure` 时，平台不向 `export` 发送握手或调用，SDK 不执行该项的 `activate`。要更改选择，先正常停用该包。消费方仍按前节逐个选择，在 `serviceContracts` 声明对应的发布者与标识，分别申请 `measure.read` 或 `export.read`。不读取进程号或猜测另一项的权限。

外壳调用 `plugins.setEnabled` 启用多能力包时，在 `name`、`stamp` 和 `enabled: true` 之外提供 `allowServices: ["measure"]`。不得省略、留空、重复、填入未声明能力或默认全选。宿主用当前清单生成确认内容。停用、单服务和无服务的包均省略该字段。外壳预览停用影响时可向 `services.list` 传入 `reviewPlugin` 指定包名，查看相应连接 `health.tasks` 中的公开编号和登记名。日常发现和普通消费方看不到这份任务清单。预览没有停止权限，最终操作重新核对当前连接。

- 一个入口最多声明 16 项。`provides` 和 `channels` 的键集合必须相同。每项仅可填写 `contract`、`taskSource`、`permissions` 和 `links`。方法、事件、工具集合和审批逐项声明。共享进程目前支持按需连接，显式平台权限可选 `journal.write`、`tools.catalog`、`tools.remember`、`skills.read`、`skills.manual`、`skills.automatic`。启动依赖、后台钩子、全局快捷键、输入槽、窗口会话和数据根目录需使用独立服务。逐次委托与直接调用不能合并到同一进程。
- 安装包中的代码能共享内存、文件和操作系统权限。只有相互信任的实现才适合共用进程。一个同步阻塞的处理器可能阻塞同进程的所有能力。任务身份、回执和注册错误按连接区分，不能提供进程级保密。
- 原生实现也可使用这一线协议。宿主先发送一行 `{"api":1,"channels":{"measure":…,"export":…}}`，每项均为原来的完整握手。每条注册、调用、响应、事件及控制帧使用 `{"channel":"measure","frame":…}` 封装。不同通道可以使用相同的请求号。收到封装的 `{"shutdown":true}` 时只关闭对应的服务，收到顶层关闭指令时退出整个进程。原有单服务握手、响应和关闭帧保持原格式。
- 本版 JavaScript SDK 提供 `serveChannels`。Rust SDK 的 `connect_registered` 仍管理一个进程级连接。原生多能力程序需自行实现上述帧的路由，不能多次调用单连接入口。
- 同包同用途的工具授权和操作回执也按通道区分。由单服务改为共享进程时，重新核对批准项、绑定与工具授权。升级按每项契约分别检查，提升 `export` 的主版本不能覆盖 `measure` 的破坏性变更。

[双能力示例](../tests/helpers/service-channels.mjs)展示如何区分连接故障和进程故障。若 `export` 缺少必需方法或注册超时，宿主不会给它发送业务参数，已注册的 `measure` 仍然可用。若进程退出或[外层帧无法分流](../src/services/worker/transport.rs)，所有通道均失去连接。逐项查看任务中断和未决写入，例如只有 `export` 有在途写入时，按导出操作号核对结果，不要把测量任务中断也算作导出失败。进程组回收前不能启动替身，恢复时也不能重放原请求。

## 服务调用其他服务

使用 `services.clients.v1` 和 `services.bindings.v1`。在调用方的 `runtimeService` 下声明 `links`。共享进程把它放在对应的 `channels.<id>` 下。以下片段允许显示服务只读取选定仪表的读数。

```json
{
  "links": {
    "meter": {
      "version": 1, "publisher": "sample.lab", "contractId": "meter",
      "permissions": ["meter.read"], "operations": ["read"]
    }
  }
}
```

先安装、启用目标。在插件管理中打开仍停用的调用方，选择服务提供方。确认时核对调用通道、双方安装、契约、方法及权限，再启用调用方。页面、同包另一服务和同名其他实现的选择相互独立。唯一候选也需选择。缺少选择或目标停用时，发现可以返回空；原实现失效不会改投。

```js
ctx.register('report', async (params, request) => {
  const meter = await request.services.discover('meter', 1)
  if (!meter) return {available: false}
  return {available: true, reading: await meter.call('read', {})}
})
```

Rust 服务先在原始请求帧上使用 `rmt_service_sdk::services::Services::from_frame(&frame)`，取得句柄后在工作线程中调用 `services.discover("meter", 1, &stop)`，再用 `meter.call("read", json!({}), &stop)`。接收线程必须继续处理回执和取消。两套 SDK 都只在当前请求内有效。保留服务选择请使用平台的绑定，不能把上次调用的句柄带到下一次。

- 目标须有发布者和可协商的契约。每项所列方法都要注册、有权调用并声明参数及结果结构。依赖视为可选，所列方法是使用该项依赖的完整条件。需要宿主确认、文件选择、任务交互、委托、技能或初始化的操作不能通过普通服务调用替代。调用方不能借用上游的工具、任务、页面身份或其他授权。
- 仅在活动的页面请求或它产生的下级调用中开放。最多向下 6 跳，同一安装不能递归进入。各通道至多有 16 个未完成的服务请求。单个请求帧最大 16 MiB，待处理请求帧合计最大 64 MiB。发现不超过 10 秒。下游期限不晚于原请求，取消和连接退出会沿原调用链传递。超时不表示下游没有产生效果。
- 发现返回原安装和连接的标识以及方法集合。宿主在派发时重查授权和激活实例，回传前核对调用链与结果结构。写入丢失回执按 `writeUnknown` 处理，只有 `notDispatched` 证明没有派发到该服务。下游服务发生的错误不改变上游 RPC 自身的派发事实。
- 线协议中宿主仅在允许的原调用外层附 `serviceClient: true`。服务发送 `{"op":"service","rpc":7,"request":2,"service":"meter","version":1}`，其中 `request` 为本通道原调用号。实际调用另附返回的 `instance`、`operation` 和 `params`。结果装在 `result.value`，错误在 `result.error`。取消仍以本通道的 `rpc` 为准。完整示例见[独立测量实现和三级调用](../src/host/headless/providers/clients.rs)。

## 按调用方发现能力

依赖下列方法清单的界面应在 `requires.capabilities` 中声明 `services.operations.v1`。必需服务写入 `frontend.requiresServices`，可选服务写入 `frontend.uses`。两者都要单独声明 `frontend.servicePermissions`。缺少必需服务时先等待，缺少可选服务时保留工作区并禁用相关操作。

`await ctx.services.discover(id, version)` 返回绑定到当前提供方的句柄。在当前消费方的绑定范围内找不到唯一、版本匹配的可用提供方时返回 `undefined`。只读数组 `operations` 仅包含提供方在 `contract.operations` 中声明、且当前界面有权限调用的方法名。`supports(name)` 用于决定是否提供某个功能。方法的 `requires` 覆盖服务的默认要求。事件订阅仍使用服务默认权限。旧清单未列出的操作不会自动出现在数组中，直接调用仍按默认权限处理。

宿主在实际派发时再次核对界面、提供方版本和授权。已取得的句柄不会自动指向同名替代服务，旧事件订阅也不会接收新提供方的事件。切换服务后重新发现并订阅。涉及写入或发送数据时，让用户重新核对目标。

从宿主候选 1.2.0 起，停用再启用同一安装内容也会使旧句柄和订阅失效。单纯刷新不会改变仍在启用的服务。可选依赖遇到变化时重新调用 `discover`，重新检查必需方法和用户意图。必需依赖变化时工作台会尝试安全卸载并重新激活工作区，未能保存的草稿仍需在原工作区处理。

自定义工作台可从插件目录和 `services.list` 读取 `activationId`，发起调用时随同 `stamp`、`expectedProvider` 传递 `callerActivation`、`expectedActivation`。核对握手时使用 `verify.activationId`。事件的 `providerStamp` 和 `providerActivation` 必须同时与绑定相符。标识只在当前宿主会话的一次连续启用期有效，不能作为授权或持久设置。公共前端 SDK 自动传递这些字段。

派发前失效返回 `notDispatched`。派发后旧调用方失效，原返回内容不交给新的调用方。只读请求可能收到 `callerChanged`，已派发的写入若无法核实则返回 `writeUnknown`。先核对原操作，禁止自动重发。旧客户端没有提供启用标识时，宿主从接收请求开始固定身份，排队、确认和写入管道前都核对原启用期。重新启用须重新握手，原任务控制和恢复票据随旧连接失效。

### 在激活前检查必需方法

调用方需要在同一页面上分次操作临时结果时，服务提供方可声明 `services.callerScope.v1`。宿主在页面请求的外层帧提供不透明的 `callerScope`。JavaScript 处理器从调用上下文的 `callerScope` 读取，Rust 原生服务使用 `rmt_service_sdk::caller_scope(&frame)`。参数中的同名字段不参与身份判断。页面换代、调用方或提供方重新激活、提供方通道变化都会得到不同值。启动请求和内部控制帧没有页面作用域。依赖此条件的操作应在缺失时拒绝。

服务可用作用域和自有请求号共同查找短期预览。预览仍应有期限、独立的一次性凭据和明确取消入口。每次使用都要重查当前授权和内容版本。不要将作用域当作授权、持久身份或跨服务关联标识，也不要把一次性凭据写入业务文档。

从宿主 0.9.8 起，依赖部分方法的工作区可以声明 `services.requiredOperations.v1`。例如计时器要求调用方有权启动和停止任务时，在 `frontend` 写入下面的字段。方法名必须有效、非空、不重复，服务必须列在 `requiresServices`。服务只实现了同一主版本的其他方法，或权限不足时，宿主仍允许其他工作区独立运行。该工作区在挂载前报告缺少的方法，提供方更换后再检查。

```json
{
  "requiresServices": { "timer": 1 },
  "requiredOperations": { "timer": ["start", "stop"] },
  "servicePermissions": { "timer": ["timer.run"] }
}
```

这个示例适用于同时声明 `start` 和 `stop` 的服务。下节示例通过任务通道停止，只有 `start` 是服务方法。可选依赖继续使用 `uses` 与 `supports()`。声明方法不会扩大授权。运行时派发仍核对调用方、提供方和权限。

### 核对进程实际注册的能力

从宿主 `0.10.0` 起，提供方可在 `requires.capabilities` 声明 `services.registration.v1`，并在 `runtimeService.contract` 写入 `contractId`、`operations` 和按需声明的 `events`。数据结构采用[受支持的 JSON Schema 子集](../crates/service-contract/src/shape.rs)。以下为 `contract` 片段。

```json
{
  "contractId": "example.timer/v1",
  "requires": ["timer.use"],
  "operations": {
    "start": {
      "write": true,
      "params": {"type":"object","properties":{"id":{"type":"string"}},"required":["id"]},
      "result": {"type":"boolean"}
    },
    "preview": {"optional":true}
  },
  "events": {
    "elapsed": {"type":"object","properties":{"id":{"type":"string"}},"required":["id"]}
  }
}
```

- 普通结构给出单一 `type`。对象支持 `properties` 与 `required`，数组支持 `items`，字符串支持由标识符组成的 `enum`。未声明的业务字段可扩展。启用注册后，未知结构关键字会在清单校验时报错。省略结构表示这部分没有机器校验。
- 需要表达可空结果、多种历史格式或严格无参数方法时，在包的 `requires.capabilities` 中声明 `services.shapes.v2`，并要求宿主 1.1.0 或更高版本。用 `{"anyOf":[{"type":"null"},{"type":"string"}]}` 表示可为空的字符串。`anyOf` 独占该层，接受 2 至 8 个结构，至少命中一个即可。结构最大嵌套深度为 12。对象可设 `maxProperties`（整数 0 至 128），`{"type":"object","maxProperties":0}` 只接受空对象。分支、必填字段和枚举的次序均不影响握手摘要。省略这些约束的旧版契约继续有效。
- Node 服务随包放置 [service.mjs](../sdk/service.mjs)。在 `activate` 返回前完成 `ctx.register` 和 `ctx.on`。SDK 从进程工作目录的 `plugin.json` 计算契约摘要，另从实际处理函数取注册表。抛出 `ctx.failure('macroConflict','修订已变化')` 可保留业务错误码。`notDispatched` 由宿主保留。Rust 使用 [service_methods! 和 connect_registered](../sdk/native/mod.rs)，将编译时的清单和实际分派表传入。
- 宿主首帧带 `registration: 1` 时，`ready` 还需报告实现主版本 `version` 和 `registration` 对象。对象包含 `api: 1`、`contractId`、`digest`、不含服务名前缀的 `methods` 以及生命周期 `hooks`。摘要计算见[公共实现](../crates/service-contract/src/lib.rs)和 `contractDigest`。`picker` 由宿主处理，不能在服务端重复注册。声明了 `resume`、`quiesce` 或 `drain` 的提供方须注册相应钩子。
- `discover` 按需等待当前进程握手。`registration` 为 `verified` 表示主版本、声明摘要、实际注册表均已核对。旧服务显示 `legacy`，只核对已声明信息。诊断中的 `declared` 表示尚未核对，`rejected` 表示注册不符。`optional: true` 允许省略处理函数，调用方若将其列为必需，只有该调用方受到影响。替换提供方后应重新发现和确认。
- 参数不符时宿主在业务派发前拒绝。已派发写入的返回结构不符按 `writeUnknown` 处理。读操作的错误结果走 `serviceProtocol`。不符合已声明结构的事件被丢弃并计入诊断。握手无法证明行为、事件先后顺序或存储格式一致，仍需独立实现验收。
- 宏编辑器用 `macro.open({revisionOnly:true})` 只读核对当前修订，返回 `{revision}`。不得在该分支切换编辑对象、开通触发或重新处理启动任务。普通 `open` 还需提供 `referenceVersion:2` 与宏库。历史、录制、调试、导入导出依赖见[功能分组](../packs/macro/features.js)。

### 为无界面命令提供只读查询

[无界面管理](工作台架构.md#无界面管理)只向已获准后台运行的服务开放命令。以下是独立回声服务的清单片段，放在 `extensions["local.rmt.workbench"]` 下。插件入口同目录放置公开的 [service.mjs](../sdk/service.mjs)。

```json
{
  "requires": {
    "runtime": {"node": ">=22"},
    "capabilities": ["services.bindings.v1", "services.registration.v1"]
  },
  "runtimeService": {
    "api": 1,
    "script": "server.mjs",
    "background": true,
    "provides": {"echo": 1},
    "contract": {
      "publisher": "example.org",
      "contractId": "echo",
      "requires": ["echo.read"],
      "operations": {
        "query": {
          "requires": ["headless.query"],
          "write": false,
          "params": {"type": "string"},
          "result": {"type": "string"}
        }
      }
    }
  }
}
```

在 `server.mjs` 注册 `query` 和后台初始化钩子。示例使用同目录的公开 `service.mjs`。

```js
import {serve} from './service.mjs'
await serve('echo', 1, ctx => {
  ctx.register('query', text => '已收到 ' + text)
  ctx.on('background', () => true)
})
```

方法只要求 `headless.query`，显式声明 `write: false` 和参数、结果结构。方法要求与结构参与握手摘要，服务默认范围不自动开放其他方法。可选方法还须实际注册。初始化、确认预览、文件选取、写入、任务交互和委托不能借此入口派发。

宿主核对该安装修订或共享进程对应通道的后台授权。完成启动、握手与后台初始化后，调用方才能[发现并查询](工作台架构.md#查询后台服务)。只读是提供方的契约承诺，不能用这个字段证明原生程序没有其他外部效果。

### 为无界面命令提供任务入口

宿主 1.9.0 增加 `tasks.headless.v1`。提供方声明 `taskSource` 和 `contractId`，注册命令并等待后台初始化完成。参考[宏服务契约](../packs/macro-service/plugin.json)和[客户端流程](工作台架构.md#无界面归档任务)。

| 命令用途 | 唯一的 requires 项 | write | 宿主最长等待时间 |
| --- | --- | --- | --- |
| 启动已批准任务并返回登记回执 | `headless.task.start` | `true` | 10 秒 |
| 查可用计划或核对原启动和写入记录 | `headless.task.query` | `false` | 3 秒 |

两种方法都要声明参数和结果结构。可另设 `optional` 与更短的 `timeout`。不附加审批、文件选择、委托或页面任务交互约束。普通页面和其他服务不能借这些专用权限发起调用。目录里的 `taskSource` 对应宿主任务来源，`write` 标记启动命令。无发布者的单通道任务服务保留 `publisher: null`，不要丢弃其余身份字段。

提供方负责核对任务授权、范围和实际调用。缺少确认时明确阻止。按请求编号先保存启动意图，取得宿主登记号并持久保存后才让任务工作。启动响应丢失时，使用原编号核对。已登记、任务完成和外部写入已生效是三个独立结论。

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
        "capabilities": ["services.capabilities.v1", "tasks.v1", "tasks.admission.v1"]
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

`server.mjs` 先等宿主确认登记，再创建计时器。每次运行各自持有停止回调，两个同名任务互不影响。

```js
import {serve} from './service.mjs'

await serve('timer', 1, ctx => {
  const timers = new Set()
  ctx.register('start', async ({seconds}, {signal}) => {
    if (!Number.isInteger(seconds) || seconds < 1 || seconds > 3600) {
      throw Error('时长应为 1 至 3600 秒')
    }
    let timer
    const task = await ctx.tasks.admit({
      name: '倒计时',
      stage: '等待结束',
      stop() {
        clearTimeout(timer)
        timers.delete(timer)
      }
    }, {signal})
    timer = setTimeout(() => {
      timers.delete(timer)
      task.finish('success', '计时完成')
      ctx.emit('elapsed', {id: task.id})
    }, seconds * 1000)
    timers.add(timer)
    ctx.log('info', '已启动计时器', {trace: task.id})
    return {id: task.id, taskId: task.taskId}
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

计时器示例仍使用旧式声明，服务名和 `taskSource` 在旧提供方中各自唯一。替换它时先停用原提供方，再启用替代插件。需要并存的实现请用[显式绑定](#同一契约的多个实现)。替代插件须实现调用方所依赖的方法、事件和数据格式。查看[宏服务](../packs/macro-service/plugin.json)的真实清单。

## 超时、取消与写入结果

`api.call(operation, params, {timeout, signal})` 接受毫秒和 `AbortSignal`。超时优先使用本次调用的值，再取方法声明，缺省 30 秒，范围 100 毫秒至 30 分钟。宿主从接收请求开始计算预算，排队、确认、进程启动和握手都占用预算。SDK 额外留出 500 毫秒接收宿主答复。提供方应把会改变持久状态或启动执行的操作标为 `write: true`。

- `notDispatched` 表示宿主确认未派发。取消已经发出的请求时，服务可通过 `signal` 协作退出。
- `writeUnknown` 表示无法确认写入结果。按业务操作编号查询回执。仍无法核实时先备份本地编辑，再读取已保存版本。禁止自动重放写入。
- 启动请求和已接收的后台任务有不同的寿命。后者通过运行 ID 停止。页面重载或取消一次查询不会代替任务停止命令。

### 核对写入与启动

[原生 SDK](../sdk/native/receipts.rs)提供 `Write::begin`、`run`、`publish` 和 `status`。同一存储入口串行核对操作 ID、业务对象、请求摘要和基准修订。先记录提交意图和暂存数据，再发布正文。重复提交同一编号被拒绝。`write-receipts.json` 保留最近 256 条、最长 30 天的详细证据。明细清理后，[已消费编号](../sdk/native/receipts/history.rs)仍然防止复用。备份应同时保留正文、暂存、回执及已消费编号文件。所有写入者，包括检查点和删除操作，都应先处理未完成的发布。宿主记录的[工具投递证据](#写操作与核对)不能代替业务提交回执。

[宏编辑器](../packs/macro/editor-state.js)通过 `writeStatus({operationId})` 核对原操作。`committed` 返回修订及必要结果，`current:false` 时不能用旧结果覆盖当前版本。`failed` 携带 `code` 和 `error`。`unknown` 且已过期或证据损坏时保留编辑并人工核对。旧服务无持久证据时，当前内容只能帮助判断下一步，无法证明哪次写入生效。共享变量等未随正文提交的状态需另行恢复。

启动类写操作应另有运行 ID。[宏编辑器](../packs/macro/task-provider.js)对 `macro.run` 的不确定结果，先在同一服务队列中查询 `macro.running`，再按需向宿主查询任务终态。保留停止入口，等待尚在传递中的终态。查不到历史时提示无法确认，避免再次启动。

## 选择入口与授权

单服务入口在 `runtimeService.provides` 声明一个服务名和正整数主版本。[共享进程](#同包提供多项服务)须另列 `channels`。`runtime` 用于宿主生命周期消息。入口二选一。

| 入口 | 约定 |
| --- | --- |
| `script` | 使用 `server.mjs`，在 `requires.runtime.node` 声明 Node.js 版本 |
| `executable` | 指向插件内 `bin/` 下的单个程序，例如 Windows 使用 `bin/timer.exe`。宿主以 `--serve` 启动它，文件名无需与包名相同 |

单服务用 `runtimeService.permissions` 声明宿主资源，共享进程按 `runtimeService.channels.<id>.permissions` 分别声明。`contract.requires` 给出默认调用要求，方法级 `requires` 可覆盖它。界面在 `frontend.servicePermissions` 中申请实际需要的调用权限。请按需声明。服务进程具备当前系统用户的权限，仅安装可信来源的程序。

| 服务权限 | 可用能力 |
| --- | --- |
| `data.private` | 同时要求 `services.storage.v1`。通过 `ctx.storage.directory` 读写当前服务的私有资料。无需存储时不声明 |
| `data.exchange` | 与 `data.private` 一起声明。额外提供 `ctx.storage.exchange` 目录，用于用户可管理的导出及交换文件 |
| `window.session` | `ctx.windowSession` 提供本次窗口会话标识 |
| `journal.write` | `ctx.log(level, message, {trace, scope, detail})` 写入日志，等级为 `error`、`warn`、`info` 或 `debug` |
| `tools.catalog` | `await ctx.tools.snapshot()` 读取已授权的工具目录 |
| `skills.read`、`skills.manual`、`skills.automatic` | 分别声明接收本次选中的阅读、手选和自动使用内容，见[按请求交付技能](#按请求交付技能) |
| `tools.remember` | 在支持保存授权的工具上提供 `await tool.remember()`，仅在用户确认后调用 |
| `service.inputs` | 配合 `services.inputs.v1` 和 `runtimeService.inputs` 声明所需的输入槽。仅本次安装的明确绑定生效 |

`contract.operations` 以方法名为键，可覆盖 `requires`，标注 `write` 或配置 `timeout`，单位为毫秒。默认 30000，范围 100 至 1800000。`approval` 可声明宿主检查的决定、授权或导入，`picker` 可使用系统文件或图片选择器。具体字段见[清单校验](../src/plugins/service.rs)。

### 取得服务资料

在宿主能力要求中加入 `services.storage.v1`，在 `runtimeService.permissions` 中列出所需的目录权限。旧版 `data.root` 已撤除。新清单不允许请求工作台根目录，也不能指定旧资料位置。没有存储权限时，握手不含 `storage`。多服务共享进程目前不能申请私有目录。

Node.js 的 `ctx.storage` 和 Rust 的 `ServiceContext.storage` 对应同一份握手记录。版本 `version` 为 1，`directory` 是服务的绝对路径，`exchange` 仅在获准后存在。不要向上推导目录，不要把凭据和执行许可写进交换文件。业务格式、备份及校验由服务负责。发现不支持的格式时保留原文件，禁止以空记录覆盖。

首次使用私有存储时，服务得到空目录。`id` 是这份存储实例的 64 位十六进制标识。确认执行或外发时，服务需要同时核对当前安装、存储实例和对应的业务对象。已核实的同来源更新可以接续资料，但仍需核对当前修订的许可。服务收到的路径只说明平台交给它哪些目录。原生程序另有当前操作系统账户的访问能力。

用户可以在停用或卸载后单独[清除一份私有资料](工具授权与迁移.md#插件资料的归属与清除)。已提交清除的目录在清理完成前不能再打开。此后同来源重新启用，服务得到新的空存储和新 `id`。即使交换目录里仍有用户文件，也必须按用户选择重新导入。服务要把自己的索引、内部历史、暂存和备份放入私有目录，不能靠外部副本静默恢复这些内容。

### 识别当前安装

`services.identity.v1` 在握手中给出当前安装的 `providerStamp`。Node.js 从 `ctx.providerStamp` 读取，Rust 从 `ServiceContext.provider_stamp` 读取。它由宿主在校验本次安装后给出，同一次安装跨重启稳定。服务若自行持久化执行信任，应声明这项能力，以安装指纹绑定该记录。指纹缺失或已变化时，仅保留数据和禁止项，重新取得用户确认后再启用自动操作。指纹本身不授予工具权限。

### 为一次安装指定输入

在 `requires.capabilities` 添加 `services.inputs.v1`。例如独立的天气服务可在 `runtimeService` 中声明 `"permissions": ["service.inputs"], "inputs": ["REGION", "TOKEN"]`。槽名须以大写英文字母开头，仅含大写英文字母、下划线和数字，每个不超过 48 字符，共 1 至 16 个，不得重复。未声明权限时省略 `inputs`。

1. 核对插件来源、完整安装指纹和启用提示中的槽名。安装指纹是插件目录中该包的 `stamp`，可从工作台的 `tools.catalog` 结果取得。它包括安装位置、清单、文件内容与安装回执。请勿使用下载包的 SHA-256 或服务名称代替。
2. 退出工作台。在启动工作台的进程中设置 `RMT_SERVICE_INPUT_<完整 stamp>_<槽名>`。例如在 PowerShell 将 `$stamp` 设为上述值，再执行 `Set-Item -LiteralPath "Env:RMT_SERVICE_INPUT_${stamp}_REGION" -Value "north"`，从同一进程启动工作台。敏感值请从私密来源注入，避免写入命令历史或项目文件。
3. 该服务在启动时从 `RMT_INPUT_REGION` 取得 `north`。未绑定的 `RMT_INPUT_TOKEN` 不存在。脚本和原生服务走同一入口。宿主不会按槽名查找同名的系统变量，也不会在握手、目录或确认界面给出值。服务不得把秘密放进日志、事件、任务或回执。

更换提供方、升级、回退或重新安装后，应核对新的 `stamp` 并按需重新指定输入。撤销时清除外部绑定，完全退出并重新启动工作台。停用可停止派发并回收服务，无法收回已交给进程的数据。同一系统用户启动的本机程序仍需用户信任。另行获准的项目构建阶段仅继承固定的系统、目录和编译工具链变量，服务输入不随构建授权传递。

### 让宿主确认敏感操作

在 `requires.capabilities` 添加 `services.approvals.v1`，将确认规则写入操作的 `approval` 对象。例如报表服务可以声明以下两项操作。

```json
{
  "publish": {
    "write": true,
    "approval": {
      "kind": "action", "field": "mode", "target": "reportId",
      "choices": {"send": "发布到团队目录", "schedule": "每天自动发布"},
      "skip": ["cancel"]
    }
  },
  "loadReports": {
    "write": true,
    "approval": {
      "kind": "import", "field": "items", "itemKind": "report",
      "itemLabel": "报表", "notice": "导入后可向团队公开。"
    }
  }
}
```

- `action` 按 `field` 指定的参数值精确查找 `choices`，只显示已核验的静态说明和 `target` 对应的目标标识。只有明确列入 `skip` 的非授权动作可直接处理。缺失或未知选择保留确认。选项和免确认值须互斥，合计最多 32 个。声明不合法时禁止启用。
- 两步确认可以声明 `"onTicket": true`。对已列入 `choices` 的操作，未传 `ticket` 的第一次调用仅可返回预览，后续带票调用才经独立确认。服务须保证首步无副作用，将一次性票据绑定到原目标、动作、参数和数据版本，提交时再次核验。以 `{ticket, summary}` 返回预览，事件也可以携带 `review: {ticket, summary}`。需要核对的主要风险放在 `summary` 数组开头，宿主按顺序展示至多 40 条。页面提交的摘要不参与确认。
- `import` 每次确认。宿主从 `field` 指定的数组按 `kind` 精确匹配 `itemKind`，显示数量、最多 12 个条目的 `name` 及静态说明。服务须检查真实导入范围。
- 宿主保留原请求，审核窗口只能答复一次。确认并不赋予额外工具、数据或进程权限。未确认、超时或取消不派发敏感请求。

### 准备并逐次确认一份不可替换的请求

例如仪表服务要把一份读数交给指定接收方。服务在自己的契约中声明 `contractId` 和两个有参数、结果结构的操作，在 `requires.capabilities` 中增加 `services.prepared.v1`。准备方法只读。提交方法的 `approval` 和 `params` 如下。

```json
{
  "approval": {"kind":"prepared","from":"preview","notice":"发布所选读数"},
  "params": {"type":"object","properties":{"ticket":{"type":"string"}},"required":["ticket"],"maxProperties":1}
}
```

1. 界面调用 `preview`。服务校验请求，在当前页面作用域内保存不可修改的内容和接收方，生成新的随机票据，返回形如 `{"review":{"ticket":"…","summary":["测点 north","读数 15","接收方 …"]}}` 的结果。票据为 16～256 个 ASCII 字母、数字、下划线或连字符。摘要含 1～40 行非空单行文本，每行最多 180 个字符，合计不超过 8192 字节，不得含票据、控制字符或方向覆盖符。避免把密钥或敏感原文放入摘要。
2. 界面调用提交方法，只传 `{ticket}`。宿主从原服务的已校验应答取出摘要，连同请求方、服务、方法、安装指纹和通知交给用户核对。宿主只保留最近 128 份有效预览，最长 180 秒。拒绝、过期、换页、换连接、摘要遗失或重复提交时须重新准备。一次准备只对应一种提交。不能经普通服务间调用、任务接管、选择器或委托绕过本次确认。
3. 服务在提交时仍须一次性取出原件，复核页面、目标、源数据版本和取消状态。一旦条件改变就拒绝。宿主核对的是来源与本次批准，无法代替插件判读业务内容或保证交付。派发后结果未知时依照该服务的操作编号查询，禁止自动重发。主动取消与容量淘汰时清理待处理内容。

## 任务和生命周期

- `serve(name, version, activate)` 先检查握手。`activate` 只做注册与本地初始化。宿主收到就绪消息后才会处理平台调用。在服务方法或后台回调里调用工具、创建任务及写日志。
- `ctx.register(method, (params, {signal, emit}) => ...)` 注册方法。`signal` 对应该次请求。在请求中用 `emit(topic, data)`，后台工作用 `ctx.emit(topic, data)`。SDK 自动加上服务名前缀。
- 使用 `publisher` 时，`taskSource` 是当前实现内部的声明。平台生成 `service:` 开头的来源，任务控制仍以快照中的公共任务 ID 和原连接为准。
- 声明 `taskSource` 后，对依赖宿主控制的工作用 `await ctx.tasks.admit(info, {signal})`。旧的 `ctx.tasks.start(info)` 只上报，不等待接纳。`info` 可指定 `id`，默认生成本地运行 ID。`task.update({stage, step, state})` 上报进度。未知总量时只传真实阶段。`task.finish('success' | 'error' | 'stopped', result)` 提交实际结果。
- 停止回调完成后才会标记已停止。停止异步操作时，回调应等待执行器确认。若等待期间任务已经自然完成，保留完成结果。暂停和继续需成对提供。`ctx.tasks.activity({name, state: 'skipped', result})` 可记录跳过的触发。
- `ctx.on('background', fn)` 接收后台初始化请求。需声明 `background: true`。只有服务的 `contract.initializer` 与工作区的 `frontend.initializesServices` 双方声明一致，且唯一工作区有权限并要求相同主版本时，宿主才会等待工作区。`ctx.on('hide', fn)` 在工作台隐藏时处理后台服务的临时资源。`ctx.on('idle', fn)` 可额外检查是否允许停用，返回布尔值。
- 任务归属由执行器在登记时给出，后续交互按登记和接管回执核验。`ctx.signal` 在服务关闭或连接中断时触发。用 `ctx.onDispose(fn)` 或从 `activate` 返回清理函数。及时保存重要修改，进程退出时的清理时间有限。

例如服务声明 `"background": true`，在 `contract` 内写入 `"initializer": "ready"` 和 `"operations": {"ready": {}}`。工作区声明 `"requiresServices": {"timer": 1}` 和 `"initializesServices": {"timer": "ready"}` 并申请操作所需权限。两边都声明宿主能力 `services.initializers.v1`。宿主最多等候 12 秒，只有指定工作区的成功回执能免去后台回调。普通消费者不会推迟启动。工作区声明的必需方法还须出现在该调用方可见的服务方法列表中。服务仍需使初始化幂等，处理回执丢失与延迟到达。

### 登记与核对任务

宿主 1.2.0 提供 `tasks.admission.v1`。依赖它的服务在 `requires.capabilities` 声明此项，并给出 `runtimeService.taskSource`。登记只确认宿主已建立任务记录和停止通道。业务授权、持久提交、持续可见的提示和执行结果各需自己的依据。缺少必要入口时不要启动。

| 对象 | 身份与用法 |
| --- | --- |
| 执行器 | `task.id` 是非空本地运行编号，最长 256 字节，不得以 `ext:` 开头。同一 SDK 连接内的在途编号不得重复。结束后可再次使用。 |
| 宿主 | `admit` 返回的 `task.taskId` 对应快照中这一行的 `id`。完整记录另有 `runId` 用于关联。控制传入当前快照记录。旧按钮、旧连接和裸运行编号都不能定位新的接纳。 |
| 传输 | SDK 私下分配连接内的正整数登记序号。业务参数和可见记录都不应依赖该序号。它与方法请求的 `id`、工具的 `rpc` 和旧任务的字符串编号分别处理。 |

Node.js 的 `info` 需有非空 `name` 和可等待的 `stop` 回调，`kind` 默认是“服务任务”。`admit(info, {signal, timeout})` 的 `timeout` 为每次等待的毫秒数，范围 20～30000，默认 5000。第一次超时只查询原登记一次。等待时被取消或停止、收到拒绝或终态、查询仍未确认都使 Promise 失败，不能退回 `start` 或另发一次业务请求。取得任务后由执行器响应停止，停止请求本身不能证明执行已结束。

Rust 的工作线程调用 `ctx.admit_task(run_id, name, &cancelled, timeout)`。保持 `listen_cancellable` 或 `listen` 的输入线程可读。取得任务后使用 `task_id()` 和 `run_id()`，在提交前和耗时工作中检查 `stop_requested()`，确认结束后调用 `finish(Outcome::Stopped, "已停止")` 或按实际结果提交成功、失败。丢弃未结算的任务会报告结果未确认。见[原生样本](../sdk/native/examples/admitted_task.rs)。同一连接的数字登记序号应由一个实现分配。

需要响应暂停、继续或主动唤醒工作线程时，从 `ctx.task_client()` 取得协商后的任务能力，调用 `client.admit(run_id, description, &cancelled, timeout, signal)`。需要关联发起方时先调用 `client.for_request(&frame)?`。使用 [Description](../sdk/native/tasks/report.rs) 声明显示信息和父任务，用 `update(Progress { … })` 报告进展。未填的字段保留原值。执行器实际暂停后再报告暂停，结束时由同一个任务句柄调用 `finish` 或 `finish_with_timing`。

`signal` 从读线程接收 `Control::Stop`、`Pause` 或 `Resume`，只通知原执行器。不要按可复用的业务编号重新查找，也不要在回调里等待其他输入、工作线程结束或宿主应答。用弱引用避免执行器和登记记录互相保活。登记等待发生在工作线程，不能持有收件线程、发布事件或停止任务所需的锁。

下表描述其他语言可使用的协议。宿主握手应同时提供 `taskIdentity: 1`、`taskAdmission: 1` 和任务来源。首个登记和后续查询都走同一连接。首次登记须为 `queued`、可停止、不可暂停或恢复，且 `name`、`kind` 与 `runId` 非空。

| 顺序 | 线上消息 |
| --- | --- |
| 登记 | `{"op":"task","id":1,"runId":"export-7","name":"导出","kind":"报表","start":true,"state":"queued","canStop":true}` |
| 宿主确认 | `{"taskAdmission":{"request":1,"state":"active","taskId":"…"}}`。仅匹配原请求的有效 `active` 可放行等待中的任务一次。 |
| 遗失时查询 | `{"op":"task","id":1,"runId":"export-7","query":true}`。返回 `stopping` 或 `terminal` 时附原任务身份，`unknown` 或 `rejected` 不附身份。 |
| 开始与控制 | `{"op":"task","id":1,"runId":"export-7","state":"running"}`。宿主发送 `{"control":"stop","run":1}`。不要把数字转成字符串。 |
| 执行器结算 | `{"op":"task","id":1,"runId":"export-7","state":"stopped"}`。自然完成或失败改用相应终态。 |

新登记按发送次序严格递增，最大序号为 9007199254740991。被拒绝的序号也已使用。原样重发已接纳的登记可取回原身份和当前状态，改动 `runId`、发起请求号或登记内容会被拒绝。查询沿用原登记序号和 `runId`，不重新发送 `start` 或 `fromCall`。宿主在连接内保留活动登记和最多 128 份已结束的[登记回执](../src/host/tasks/admission/receipts.rs)，优先保留较大序号。明细被淘汰后查询可能返回未知，旧序号仍不能复用。

**向工作区展示任务。** 只查看自己发起的工作时声明 `tasks.visibility.v1` 并申请 `tasks.own`。为后台服务提供专用界面时，按[任务权限](插件开发.md#任务权限)申请 `tasks.service`，在 `frontend.taskService` 填必需服务名，在 `frontend.taskSource` 填提供方声明的来源。宿主按真实绑定和双方启用期筛选记录。仅获摘要时没有 `runId`、结果或审批材料，控制还需单独授权。

两次运行可能先后使用同一本地编号 `export-7`。在 `ctx.tasks.present(source, adapter)` 返回的视图中，用 `view.prompt({id: runId, taskId, approval})` 展示原项，以 `view.forget(runId, taskId)` 撤下它。只凭本地编号无法唯一匹配时不要猜测。控制使用 `await ctx.tasks.control(record, 'stop')`，传入快照中的整条记录。服务任务进度变化后，停止仍指向原任务，暂停和继续则须匹配当前修订。收到停止后不要重新开放控制，执行器只报告一次实际终态。

**恢复历史。** 连接中断后不能从历史重建控制或续发旧登记。[任务历史](../src/host/tasks/history.rs)异步落盘，重启时将未结束的记录标为中断。旧格式首次改写前保留按原件摘要命名的备份。历史缺行、中断或停止都不能证明外部操作未发生，跨重启核对请查[业务回执](#核对写入与启动)和[工具操作记录](#写操作与核对)。

### 持续状态提示

持续展示是单项任务的启动条件。用它约束需要用户随时看见状态的工作。独立服务声明 `tasks.indicator.v1`、`tasks.admission.v1` 与 `taskSource`。JavaScript 在 `ctx.tasks.admit` 或原调用的 `admitTask` 中传入 `indicator: true` 和停止回调。Rust 用 `ctx.task_client().require_indicator()?`，按需调用 `for_request`，再用 `admit`。必须等到成功回执才能开始工作。旧宿主、仅有单向上报能力或没能确认登记时都应取消。普通任务不用声明此要求。

其他语言先核对握手中的 `taskIndicator: 1`，只在上述数字登记帧里加入 `"indicator":true`。排队时会出现在摘要，首个合格窗口确认显示后才交付 `active`。查询、重发登记和进度上报均不能跳过等待。首次显示须在 3 秒内完成。超时或启动前取消后，迟到的确认不能放行。任务登记后不能通过进度上报增删提示要求。多个合格窗口可同时显示同一任务，关闭其中一个只撤回该窗口的确认。最后一处有效显示消失时，宿主按原登记请求停止，执行器完成清理后报告真实结果。

独立展示插件声明[窗口权限](插件开发.md#任务权限)。宿主向私有窗口推送 `window.onTasks(snapshot,config)`，需持续显示的活动记录带有 `indicator: true`。展示方收到 `window.onTaskIndicator(token)` 后，核对当前帧可见的任务，调用 `window.ipc.postMessage(JSON.stringify({indicator:token,ids}))`。仅回复本窗口正在显示的公开任务号，空数组撤回本窗口的全部确认。不要使用上次结果或包含已折叠、静音、隐藏、超出显示区域的行。窗口无法继续展示时立即发送 `{visible:false}`。宿主核对窗口、启用期、一次性标识及任务范围。超过 2 秒没有续报，原确认失效。工作区与任务中心的普通订阅不会取得这项资格。

参见[灵动岛](../packs/island/window.html)、[独立服务和第二个展示窗口](../tests/helpers/task-indicator.mjs)与[原生示例](../sdk/native/examples/admitted_task.rs)。这里的确认依赖获准运行的窗口如实报告所绘内容。它不能证明用户实际看见了某个像素，也不能代替用户确认操作。

### 显式声明启动条件

需要等待工具发现的进程声明 `services.startup.v1` 和 `contract.startup.afterDiscovery: true`。必须使用特定工具时，在 `contract.startup.requiredTools` 按 `toolSets` 别名列出 `{plugin,server,rawName}` 数组。宿主分别核对发现状态、工具存在和授权策略。单独拥有工具权限不会让服务等待整轮发现。工具刷新期间仍可变更其他插件，旧目录的迟到结果会被丢弃。

### 自动调度服务的停用和重启

`runtime.idle` 只报告查询时刻的空闲情况。能自行启动任务的服务需要在检查后继续阻止新调度。声明宿主能力 `services.quiesce.v1`、`background: true` 和 `contract.quiesce: true`。Node.js 服务注册以下回调，示例中的 `scheduler` 由插件提供。

```js
ctx.on('quiesce', ({signal}) => {
  // 同一个调度循环内检查并暂停，保留用户手动暂停的状态
  const hold = scheduler.tryHoldIfIdle()
  if (!hold) return false
  signal.addEventListener('abort', () => {
    if (!ctx.signal.aborted) hold.release({skipMissed: true})
  }, {once: true})
  return true
})
```

SDK 在等待和持有期间拒绝普通方法和新任务。插件负责同步暂停自身的定时器或事件源。返回 `true` 后继续持有，直到宿主提交停用并关闭连接，或在原连接上用相同请求 ID 撤销。未能在停用检查时限内完成、其他服务拒绝及后续操作失败都要释放已取得的暂停。撤销只解除这次停用带来的暂停，跳过期间已错过的触发。进程关闭时 `ctx.signal` 会先终止。原生实现见[宏服务](../packs/macro-service/lib.rs)和[触发调度](../packs/macro-service/macros/triggers.rs)。

### 只跟进已经接纳的任务

如果工作区刷新后需要找回待决定事项，或在停用等待中需要完成一项业务操作，提供方须声明 `tasks.admission.v1` 与 `tasks.continuation.v1` 两项必需能力、任务来源 `taskSource` 和带 `contractId` 的契约。下面是 `operations` 中的一组方法，完整的[清单扩展](../sdk/native/examples/admitted-task.json)和[独立实现](../sdk/native/examples/admitted_task.rs)使用相同规则。

```json
{
  "start": {"task": {"opens": "transfer"}, "result": {"type": "string"}},
  "inspect": {
    "task": {"continues": "transfer", "field": "job"},
    "params": {
      "type": "object", "required": ["job"],
      "properties": {"job": {"type": "string"}}
    },
    "result": {"type": "string"}
  }
}
```

在同一契约内，`opens` 定义可以发起工作的组，`continues` 只跟进该组内的一项工作。组名由提供方定义。`field` 必须对应参数对象中必填的顶层字符串。此类方法不能同时要求文件选择器、运行授权或委托。普通方法不受影响。修改已有组、将普通方法限制为只能跟进或更换身份字段都要按破坏性变更处理。

在 `activate(ctx)` 中注册方法。调用方保存返回的宿主任务号，刷新后再通过原能力调用 `inspect`。宿主按启用期核对发起方、原提供方、能力、连接和任务，照常核对方法权限、参数、必要的可信确认和结果。单次跟进从宿主接收时起最多等待 30 秒，可信确认和排队计入时限。超时后先核对原操作，写入结果不明时不自动重发。任务号用于查找记录，单独持有该号没有跟进资格。

```js
ctx.register('start', async (_, {admitTask}) => {
  const job = await admitTask({id: 'transfer-1', name: '等待核对', stop() {}})
  return job.taskId
})
ctx.register('inspect', ({job}, {task}) => {
  if (task?.taskId !== job) throw Error('原任务已失效')
  return task.id
})
```

示例用本地编号定位一个可停止的等待项。实际服务应在接纳后启动工作，在停止回调中完成真实清理，并在自然结束时调用 `job.finish()`。只有发起方法能得到本次调用的 `admitTask`。普通 `ctx.tasks.admit` 不建立业务关联。跟进方法收到的只读 `task` 带有 `id` 和 `taskId`，协商接管后还含有 `interaction`。有业务副作用时，服务仍须核对当前业务凭据、决定版本和是否已经处理。用[独立样本](../tests/helpers/service-channels.mjs)核对拒绝、同意、过期和终态。工作区被停用、替换后再启用不会恢复旧资格。

原生协议通过 `hello.taskContinuation: 1` 协商。发起调用的顶层 `taskOrigin: true` 允许在首次任务登记中附 `fromCall` 指向当前请求号。跟进帧的顶层 `continuation` 同时包含宿主 `taskId` 和连接内的 `admission`。Rust 提供 `ServiceContext::admit_task_for` 与 `Task::matches_continuation`。业务参数内同名字段无效。登记时，发起调用须已派发到原连接，且仍在途、未超时、未取消。接纳后发起方法正常返回不影响任务。任务结束或服务连接断开时关联失效，历史不能重建它。

例如甲和乙都能调用 `inspect`，甲通过 `start` 发起任务。甲刷新页面后仍可核对，乙即使看得到任务号、获准停止任务，也须另行[申请接管](#经确认接管一项任务)才能处理业务。切换标签或同一插件在本次启用期内打开另一个页面不需要接管。

### 经确认接管一项任务

普通工作区只能跟进自己在连续启用期内发起的工作。跨工作区交接须由提供方和接收工作区都在 `requires.capabilities` 声明 `tasks.handover.v1`。这是在[任务跟进](#只跟进已经接纳的任务)之上的另选能力。接收方还须声明界面权限 `tasks.handover`，获得接管方法所需的服务权限，且至少获准使用一个同组跟进方法。发现服务时按实际注册和这些权限过滤方法。

在提供方 `operations` 中加入下列方法。这里的 `transfer` 对应上文的 `start` 和 `inspect`。接管方法须有单独的服务权限，至少有一项不在该契约默认的 `requires` 里。声明写入和返回结构，参数只能是目标任务号。接管和业务决定分两次调用，接管方法不能捎带审批规则、选择文件、运行授权、回执查询或工具委托。

```json
{
  "take": {
    "task": {"takesOver": "transfer", "field": "job"},
    "requires": ["transfer.take"],
    "write": true,
    "params": {
      "type": "object", "maxProperties": 1, "required": ["job"],
      "properties": {"job": {"type": "string"}}
    },
    "result": {"type": "string"}
  }
}
```

接收方使用公开服务调用 `const seal = await service.call('take', {job})`。任务号可由用户指定，或来源于已获授权的任务列表。用户在宿主的确认窗口核对任务、双方、服务和方法范围。确认不自动代答待决事项。没有可用的可信确认入口时拒绝请求。

提供方在自己的方法中核对业务阶段、目标工作区和待交接内容。只有本次接管才能取得 `handover`。它给出 `from`、`to`（含插件名、安装修订和启用标识）和拟议的交互标识 `id`。下例假定服务有自己的待办表 `pending`，且每项在本连接已接纳。表内保留当前凭据和至多一份候选凭据，任务结束即清理。

```js
ctx.register('take', ({job}, {task, handover}) => {
  const item = pending.get(job)
  if (!handover || task.taskId !== job || !item?.canTransferTo(handover.to))
    throw Error('这项工作当前不能交接')
  const seal = item.proposeCredential(task.interaction, handover.id)
  return handover.accept(seal)
})
```

- `handover.accept` 只返回本次服务提议。服务生成自己的新凭据，旧交互仍然有效，直到宿主核准切换。服务不得在提议中执行业务决定、撤销旧资格或向其他入口发布新凭据。
- 宿主核对原连接上的应答、结果结构、有效期、任务和两端启用期后切换。后续请求中的 `task.interaction` 由宿主给出。只有它与候选标识匹配时，服务才能使用该候选凭据，并须分别核对业务权限与决定版本。标识本身不是业务凭据。
- 同一任务的接管与普通跟进不能同时派发，不妨碍停止和其他任务。切换成功后，原持有人排队中的请求、旧凭据和并发的其他申请失效。交回原工作区也会产生新的交互标识。任务号、生产者、原发起记录以及查看、控制、工具和存储权限保持不变。
- 用户或服务拒绝、任务已结束、回执错配时不更换持有人。原工作区已经停用时，可在宿主明确提示原工作区断开的情况下重新申请接管。
- 返回值丢失时，使用同组已授权的查询方法核对当前事项和交互资格。当前持有人可以按业务规则重新取得有效凭据。不得自动重发接管或执行操作。原服务已退出时只能根据可核实的持久记录恢复。
- 原生服务通过 `hello.taskHandover: 1` 协商。原连接顶层 `continuation.interaction` 是当前交互。接管请求另带顶层 `handover`。Rust 使用 `Task::interaction`、`Task::handover` 和 `Handover::accept`。成功回复除原请求号和业务返回值外，还须用顶层 `acceptedHandover` 回送候选标识。宿主剥离标识后才交付返回值。参见[完整清单](../sdk/native/examples/admitted-task.json)、[Rust 样本](../sdk/native/examples/admitted_task.rs)和[宿主交互切换逻辑](../src/services/continuation/ownership.rs)。

### 等待任务收尾后停用

独立服务插件可在 `requires.capabilities` 加入 `services.drain.v1`，在有 `contractId` 的服务契约声明 `drain: true`，并注册 `drain` 钩子。当前入口用于已有在线进程、没有界面、技能或项目进程入口的独立服务包。共享进程的每个有效连接都须支持等待，注册已被拒绝的项仍会列入强制结束的影响范围。已有任务运行时，暂停新工作可以成功，空闲检查必须失败。仅支持 `idle` 或 `quiesce` 时先结束任务，再走普通停用流程。

在 `activate(ctx)` 内记录本次暂停。下面的计时器仅示范调度入口，`userPaused()` 读取插件原有的暂停设置，`tick()` 处理本次到期的工作。实际运行任务仍须先取得登记回执。插件应同时覆盖自己的外部触发、子任务与其他调度入口。业务收尾若在登记任务和调用之外继续，须一直在 `idle` 钩子中报告忙碌。

```js
const holds = new Set()
ctx.on('drain', ({signal}) => {
  holds.add(signal)
  signal.addEventListener('abort', () => holds.delete(signal), {once: true})
  return true
})
const timer = setInterval(() => {
  if (ctx.signal.aborted || holds.size || userPaused()) return
  tick()
}, 200)
ctx.signal.addEventListener('abort', () => clearInterval(timer), {once: true})
```

- 返回 `true` 前先关掉新工作的入口。暂停失败可返回 `false`。异步准备时先监听撤销信号，并在任何等待点后核对信号，避免迟到的完成回调覆盖新状态。撤销仅释放此信号对应的一次暂停，不能重播错过的触发。
- 暂停期间 SDK 拒绝新任务、普通方法和后台启动。已接纳的任务可以自然完成或响应控制，已有调用可回复。服务不能利用已取得的工具目录发起新调用。释放资源、既有取消与确认、核对已有操作和报告终态仍能继续。需要新请求的业务交互只能走[已接纳任务的跟进](#只跟进已经接纳的任务)。无法限制到原工作范围时应保留原停用流程。
- 原生协议在原连接用 `runtime.drain` 请求暂停。以其请求编号作为持有凭据，`runtime.drained` 携带 `{"reservation":原请求编号}`，只对仍持有且工作已经收尾的连接返回 `true`。撤销帧的 `cancel` 对应原暂停请求。查询本身的请求号不能解除暂停。仅声明能力或原生进程只实现空闲检查均不足以启用此流程。
- 每个启用期最多有一项等待。开始等待会使原队列中尚未派发的普通请求失效，取消后也不会补发。仅在 `preparing` 和 `waiting` 且尚未提交停用时，可在原连接上跟进仍有效的已接纳任务。不能为跟进启动新进程或借另一通道执行。

**外壳如何跟踪停用。** 调用 `request('services.list', {reviewPlugin: name})`，从返回值选取 `canDrain` 为真的服务，调用 `services.drain` 时传入 `{name, stamp, activationId, service, instance, action: 'begin'}`。`name` 是包名，`service` 是服务名，`instance` 来自 `health.instance`。此后的决定沿用这些身份字段，带上宿主返回的 `waitId`。关闭面板只停止观察，再次打开时从原服务的 `drain` 读取状态。等待属于宿主会话，不能写进用户暂停设置。参见[外壳接线](../packs/workbench/views/service-drain.js)和[宿主状态转换](../src/services/drain.rs)。

| `drain.phase` | 外壳处理 |
| --- | --- |
| `preparing` | 正在向各连接请求暂停，任一项失败会撤销本次等待。 |
| `waiting` | 已阻止新工作。可停止原任务或用 `action: 'cancel'` 取消等待。宿主继续核对执行器、任务、在途请求和服务发起的工具调用。 |
| `ready` | 工作已收尾，可取消或提交停用。提交时宿主再次核对。 |
| `closing` | 等待进程组退出和任务记录结算，仅观察进度。 |
| `closed` | 进程组已退出，核对中断记录与未确认写入后，可取消或提交停用。 |
| `unconfirmed` | 无法确认进程组退出。保留启用偏好，完全退出工作台后再核对，不启动替身。 |

等待满 30 秒且 `timedOut` 为真时，`extend` 可重新计时并使旧票据失效。用户选择核对强制结束时，用 `prepareForce` 取得 `{ticket, affected}`，展示同一进程各通道的任务和请求数。用原票据发 `cancelForce` 放弃这次强制结束，或发 `confirm` 进入宿主确认。连接、任务或请求的派发状态变化后须重新核对，恢复票据不能代用。

强制结束只结束进程。用户决定完成停用时，先保存受影响工作区，再提交 `plugins.setEnabled` 的 `{name, stamp, enabled: false, waitId}`。提交结果不明时重读当前安装、启用状态和等待记录，禁止仅凭超时再次提交。

### 进程断线与恢复

- 入队失败和宿主确认尚未派发的失败可延后重试。间隔由 2 秒递增至最多 60 秒。服务不能自行返回 `notDispatched` 来要求宿主重发。已派发但回执不明的启动操作不会在新进程上重放。
- 支持恢复的后台服务声明 `services.resume.v1`、`background: true` 和 `contract.resume: true`。Node.js 服务注册 `ctx.on('resume', fn)`。原生服务实现 `runtime.resume`。该方法只恢复必要状态，不重做启动动作。宿主等待它成功后才接收普通调用。未声明恢复的服务在启动可能已经派发后不自动重启后台任务。
- `services.list` 的 `online` 描述连接，`background` 描述后台状态。取值包括等候工作区 `waiting`、初始化 `starting`、已确认 `ready`、退避 `retry`、恢复中 `resuming`、失败 `failed`、需要人工处理 `manual`。旧进程的回执不能确认新进程的状态。恢复失败时先核对任务结果和日志，再决定是否重新启用。
- 宏服务恢复时读取已保存的宏库，跳过启动宏并保持自动触发暂停。确认草稿、运行记录和触发条件后，使用宏编辑器恢复自动触发。恢复前会复核保存版本，编辑中的草稿或版本冲突会阻止恢复。

单次超时只取消该请求。持续无响应时宿主暂停向该实例派发新请求。插件中心显示健康状态、待核对写入数量和限量诊断分类。先正常停用，必要时在插件中心和宿主确认框中核对同一进程中的全部能力、任务名称、公开编号及请求数量。确认时宿主重新核对原连接、无响应状态、任务和请求，发生变化就取消本次恢复。旧进程组确认回收后才重连。人工恢复也只走恢复钩子。诊断不会保留服务的原始标准错误内容。

[未决写入诊断](../src/services/health.rs)按包名、安装修订、服务名和主版本分别保留，当前宿主会话内最多 30 分钟、每组最多 128 条，超额另有提示。同一修订重新启用后仍可看到数量。诊断过期或重启后数量归零，仍应按原操作编号查询持久回执。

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

工作台 1.0.0 起，工具长期授权区分调用包修订。多个服务可使用相同的用途分类，服务名和工具集别名不能代替调用包身份。需要读取来源设置的工作区请声明 `tools.callerPolicy.v1`，按[工具授权与迁移](工具授权与迁移.md)读取当前目录。

可选的 `contract.policySources` 按授权域提供 `label`、`title`、`help` 等说明。工具集映射与授权仍由宿主检查。Rust 服务使用 `Registry::tools(alias)` 和 `monitored_tools(alias, node, monitor)`。

每个工具有 `spec` 和 `invoke`。需要监控时，调用 `ctx.tools.entries(mode, {monitor: node})`。调用选项可包含 `trace`、`scope`、`selector` 和 `beforeClick(signal)`。宿主要求再次校验时，回调应返回最新校验字符串，校验失败则抛错。工具只对当前服务连接和当前批次有效。

### 按请求交付技能

技能包只需提供 `skills/<name>/SKILL.md`，可以没有代码。示例由一个文书工作区和排版服务使用。相对路径由提供方声明，调用方只选择资料 ID。

```yaml
---
name: outline
description: 检查标题层级和目录次序
x-workbench:
  version: 1.0.0
  requires:
    capabilities: [skills.access.v1]
  optional:
    services: [{name: index, version: 1, publisher: sample.lab, contractId: index}]
    tools: [{plugin: spelling, server: words, rawName: check}]
  resources:
    - {id: styles, kind: reference, version: 1.0.0, path: references/styles.md}
---
先列出层级缺口。只有选中拼写检查工具时才建议检查拼写。
```

`requires` 和 `optional` 可列宿主能力、已绑定服务和本次工具范围。消费方的服务声明、发布者、契约、主版本和可调用方法均参与核对。必需项缺失时仍可查看说明，有阅读权限时可单独阅读原文，禁止按指引执行。可选项缺失由消费方按 `limited` 降级。每份技能最多 32 项资源，类型为 `reference`、`template`、`example`。只接受 `references`、`templates`、`examples`、`assets` 目录中的 UTF-8 文本，扩展名限小写 md、txt、csv、json、yaml、yml。单文件至多 1 MiB，单份技能含资料至多 4 MiB。目录不返回文件路径或正文。

工作区和接收服务分别声明 `requires.capabilities` 含 `skills.access.v1`。公共 SDK 只运送数据。正文的作用、同轮合并和冲突解释属于消费方。

| 目的 | 工作区权限 | 服务方法与权限 |
| --- | --- | --- |
| 查看说明 | `skills.catalog` | 目标方法声明 `skills`，且调用方原本可调用该方法 |
| 阅读原文 | 额外声明 `skills.read` | `modes` 含 `read`，服务声明 `skills.read` |
| 手动使用 | 额外声明 `skills.read`、`skills.manual` | `modes` 含 `manual`，服务声明 `skills.read`、`skills.manual` |
| 发现自动候选 | 额外声明 `skills.discover` | 只能列出允许自动选择的候选 |
| 自动使用 | 额外声明 `skills.read`、`skills.discover`、`skills.automatic` | `modes` 含 `automatic`，服务声明 `skills.read`、`skills.automatic` |

例如，排版服务为 `contract.operations.format.skills` 声明 `{"modes":["manual"],"toolSet":"review","selection":"tools"}`。其中 `review` 是该服务已有的 `contract.toolSets` 别名，`tools` 是实际入参中的工具名数组。两项可一并省略，此时没有可用工具。接收方法须有可注册的契约，不能同时承接审批、工具委托、文件选择、旧运行归属、接管交互或回执查询。共享进程的权限和契约逐项声明。

```js
const provider = await ctx.services.discover('typeset', 1)
if (!provider?.skillOperations.includes('format')) return
const entries = await provider.skills('format', {tools, automatic:false})
// 仅在用户点选当前目录的一项并指定附件后调用
async function submit(picked) {
  if (!entries.includes(picked) || !picked.modes.includes('manual')) return
  const {id, revision, context} = picked
  const skills = [{id, revision, context, mode:'manual', resources:['styles']}]
  return provider.call('format', {tools, text}, {skills})
}
```

普通调用省略 `skills`。选用时最多 8 项。提交记录含来源身份、版本摘要、当前授权范围、模式和资源 ID。手选优先，同组保持请求顺序。同一技能的重复选择不会扩大附件范围。发起方、接收服务、方法、技能及资料会进入本次宿主确认。拒绝、超时、无审批通道或提交前依赖变化都会阻止交付。一次交付的正文和资料合计按 JSON 字节数限制为 4 MiB。

JavaScript 服务在每次处理函数的第二参数读取 `context.skills`。Rust 服务在解码业务参数前调用 `rmt_service_sdk::skills::take(&mut frame)?`。服务只使用本轮外层消息提供的 `instructions` 和 `resources[].text`，业务参数中的同名字段没有交付资格。技能不能提升工具权限。旧的 `services.skills.v1` 与按命令查正文的接口已撤除，依赖此能力的插件需更新清单和处理函数，旧授权不会转成新选择。示例测试见[两个独立消费方](../src/host/headless/providers/skills.rs)。

### 写操作与核对

依赖操作证据的服务在清单声明 `tools.operationEvidence.v1`，宿主最低版本为 1.2.0。每次独立意图调用一次 `ctx.tools.operation()`，在发出前将编号与本服务的业务记录关联。以下示例由业务服务提供 `recordIntent`、`acceptReply` 和 `requireReview`。三个函数只处理本地状态。授权和参数检查仍须在调用前完成。

```js
const operation = ctx.tools.operation()
await recordIntent(operation.id)
let result
try {
  result = await tool.invoke(args, {operation, signal})
} catch (error) {
  return requireReview(operation.id, error.evidence ?? {delivery:'unconfirmed'})
}
return acceptReply(operation.id, result)
```

一次性调用可省略 `operation`。SDK 自动分配编号，派发后的异常带有 `operation` 和 `evidence`。编号在宿主调用信封中传递，不改变工具参数。用 `await ctx.tools.status('actions', id)` 或原生 `Registry::operation_status` 核对非只读工具的记录。`actions` 是本服务在 `toolSets` 声明的别名。查询仍须获准使用对应来源和工具定义，旧批次或编号不能代替现有权限。

回执包含 `id` 和按顺序排列的 `attempts`。每次尝试都有 `number`（从 1 开始）、`startedAt`（Unix 秒）、`state` 和 `evidence`。分别核对[尝试状态与投递证据](../crates/protocol/src/domain.rs)。

| 观察 | 下一步 |
| --- | --- |
| `failed` 且 `evidence.delivery === 'notSent'` | 该次未发出。仅当仍有授权、预算且业务策略允许时，才可沿用原操作句柄再次尝试。 |
| `blocked` | 已被中止或拒绝，即使未发出也不能继续尝试。 |
| `unresolved` 或 `delivery: 'unconfirmed'` | 可能仍在执行、回复丢失或终态未落盘。保留编号，核对原目标和业务回执。 |
| `delivery: 'responded'` | 工具已应答。`returned` 表示正常返回，不能证明外部提交。错误应答可附提供方自报的 `reported`（`none`、`unknown`、`applied`）。 |

例如[追加一行后报错的工具](../tests/fixtures/write-operations.mjs)可以报告 `reported: 'none'`，文件里却已经多了一行。不要把它当成 `notSent`，也不要另起编号绕过限制。即使当前内容符合预期，也须另查是哪次请求产生了效果。

允许重试时，保持同一连接、工具句柄、授权修订、参数、目标选择器和点击前核对方式不变。JavaScript 再次传入同一 `operation` 对象，Rust 用 `Operation::next_attempt()` 产生 `Dispatch.operation`，从 `CallError::evidence()` 读取观察结果。SDK 不自动重发。重连后可按原编号查询，不能从编号重建句柄。

**保存和恢复。** 宿主先保存调用意图，成功后才向非只读工具派发，随后单独记录结果。[工具回执](../src/mcp/operations.rs)保存操作编号、身份和请求的摘要、投递事实，以及适用时的原结果查询范围摘要和独立核实的效果，不保存参数原文、工具结果或确认票据。明细最多分为 256 片，按需创建，每片最多 32 项，每项最多 128 次尝试，自首次尝试起最多保留 30 天。容量不足时可提前归档。已用编号归档每片上限为 16 MiB，无法容纳时拒绝该片的新写入。

停止写入后，将 `tool-receipts.index` 和整个 `tool-receipts/` 目录一起备份，包括待发布文件。[恢复时](../src/mcp/operations/store.rs)只认与索引摘要一致的明细和归档。分片损坏时保留原件，其他可核实的分片仍可用。索引丢失或损坏时不能扫描剩余文件重建空白记录。若整套资料被删除或回滚，本机可能已无记录可查。查无记录时先核对目标与完整备份，不清空回执、不自动重放。

### 按原操作核对写入

宿主 1.8.0 和原生 SDK 0.4.0 提供 `tools.operationHistory.v1`。需要这项能力的服务在 `requires.capabilities` 中声明。服务按运行保存原操作号、尝试号、工具绑定和实际参数摘要。调用 `Registry::operation_evidence(mode, id, &binding)` 时，`mode` 使用原工具集别名，`id` 使用原操作号。`binding` 包含派发时的 `plugin`、`server`、`rawName`、`sourceStamp`、`definition` 和 `argumentsDigest`。最后一项按[宿主的序列化与摘要算法](../src/mcp/operations.rs)计算，使用变量解析、参数校验后实际送出的参数。

查询返回 `receipt` 和 `verified`。前者按尝试号列出宿主的投递记录。后者仅适用于最后一次尝试，取值为 `applied`、`partial` 或 `null`。没有可核实效果时不能把成功响应、工具自报或当前目标状态当作本次提交证明。查询不调用工具，也不会恢复已撤销的执行授权。宿主核对原调用服务安装、通道、工具集及其范围和原绑定。委托、旧版回执、过期记录以及仅有操作号的请求均不能取得这项历史访问权。

**本机追加示例。** [独立工具](../tests/fixtures/write-operations.mjs)在非只读工具的 `tools/list` 声明中加入 `"_meta":{"local.rmt/append":"jsonl-v1"}`。这项约定只接收一个字符串参数 `text`，只核实向本安装的 `PLUGIN_DATA/records.jsonl` 追加一条 UTF-8 记录。工具读取 `tools/call` 的 `params._meta['local.rmt/append']`，按 `id`、`number`、`nonce`、`text` 的顺序将操作号、尝试号、单次标识及 `arguments.text` 编成紧凑 JSON，末尾写一个换行。缺少标识时应拒绝写入。

手动视图和委托调用也会收到当次追加标识。标识只用于执行本次请求，不赋予历史查询权限。

对有历史查询权限的调用，[宿主](../src/mcp/append.rs)在调用前后独立检查固定目标、旧内容和新增字节。新增一条完全匹配的记录才能核实已生效。只写入带完整标识和部分内容的前缀时记录部分生效。目标超过 4 MiB、旧记录无法解析、内容冲突、重复追加或缺少证据时保留未知。回执保存当时核实的结论，不保存文件内容，也不保证文件以后没有变化。其他外部效果须另有核实依据。

### 快捷键与工具筛选

设置 `contract.shortcuts: true` 后，使用 `await ctx.shortcuts.register(key)` 注册快捷键，`held(key)` 查询已注册的键，`drain()` 读取按键与时间戳，`unregister(key)` 释放。先通过 `ctx.on('emergency', fn)` 注册优先停止处理，再逐键调用 `await ctx.shortcuts.arm(key)`。用完调用 `await ctx.shortcuts.release(key)`。宏服务默认使用 Ctrl+Alt+End，也可配置备用键。宿主按键通知每个订阅连接。

宿主在 hello 中用 emergencyReceipts 为 true 表明支持回执。支持的服务在 ready 中同样声明。双方协商后，宿主在 emergency 通知中附带本连接的字符串 emergencyReceipt。处理函数完成后原样返回该字段和布尔值 accepted，处理失败返回 false。旧连接仍只收 emergency 通知。每个连接仅跟踪最近一轮，连续排队的请求会合并。诊断 health.priorityStop 可取 pending、received、failed、legacy 或 unconfirmed。三秒未确认或连接中断时报告状态，迟到的本轮回执可更新状态。services.priorityStop 事件只反映通知处理情况，任务结束、输入释放和暂停落盘需分别核对。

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

### 逐次确认的工具委托

适用于前台插件请共享服务执行一次确定的工具调用。例如甲、乙都能使用同一个整理服务，只有甲可请求写出一个约定产物。服务能决定是否执行，工具目标、完整参数和结果范围由宿主按本次原始请求固定。发起方和服务都要声明宿主能力 `tools.delegation.v1`，最低宿主版本为 1.2.0。

见[可运行的三方声明](../tests/fixtures/delegation.json)。每项内容放在相应包的 `extensions["local.rmt.workbench"]` 下。

| 角色 | 声明及责任 |
| --- | --- |
| 发起插件 | 照常声明服务依赖和方法权限。另在 `frontend.toolDelegations.relay.save` 填写完整的 `tool` 三元组和 `deliver` 字段列表。未声明、目标不同或少一个交付字段都不能调用。 |
| 共享服务 | 使用带 `contractId` 的契约。每个方法声明 `write: true`、`delegation: {"toolSet":"send"}`、`params` 和 `result`。别名只指向一个明确的 `interactive` 工具。不能同时开放普通方法、目录、记住授权、快捷键、主动事件、日志、任务、自动启动或后台执行。 |
| 工具包 | 在 `delegatedOutputs` 中按 `服务端名称/工具原名` 列出允许交付的顶层字段。工具仍须对交互调用开放。实际交付范围取方法约定的字段，超出工具声明时拒绝。 |

发起插件沿用服务发现与调用入口。返回对象由宿主从真实工具结果提取。

```js
const relay = await ctx.services.discover('relay', 1)
if (!relay?.supports('save')) throw Error('当前调用方不能申请写入')
const {artifact} = await relay.call('save', {text: '一条记录'})
```

服务处理器只消费本次许可。允许执行时调用 `delegate()`，成功应答为 `null`，不带工具原文。服务转交自选字段、额外参数或再次执行都无法扩大许可。

```js
ctx.register('save', async (_params, {delegate}) => {
  if (!delegate) throw Error('当前请求缺少委托')
  await delegate()
})
```

原生服务在解析业务参数前用 `mcp::Delegation::take(&mut frame)` 从宿主信封取出许可。在工作线程调用 `execute(self)`，保留标准输入线程处理应答与取消。成功后向原请求返回 `value: null`。参见 [Rust 示例](../sdk/native/examples/delegated_relay.rs)和 [JavaScript 对照样本](../tests/fixtures/delegation.mjs)。

- 参数及产物各为含 1 至 8 项必填字段的扁平对象。字段名沿用工具标识符规则。值限字符串、数字、整数或布尔值。输入必须能完整出现在确认窗口，序列化后最多 768 字节，拒绝控制字符及影响文字方向的隐藏字符。产物每个字符串最多 4096 字节。
- 默认每次请求分别确认。宿主在确认前固定工具和完整参数，向服务交付参数前、实际调用工具时和返回产物前均复核身份、授权和工具定义。[一次性许可](../src/services/delegation.rs)只属于原发起插件、页面、请求和服务连接。换目标、重连、更换修订、停用后恢复、撤权后再允许都不能复用。没有可信确认入口时拒绝调用，不能改走直接授权。
- 两个发起方同时调用时，产物按原请求交付，取消其一不影响另一项。工具返回额外字段时，宿主只提取约定字段，服务自己的错误文本和响应正文不作为产物。工具提供方负责字段内容的真实性和保密性。
- 若写入已完成但交付前撤权，工具记录可以是 `returned`，发起方却会收到 `writeUnknown` 且拿不到产物。缺字段、结构不符或伪造响应也会阻止交付。取消和服务断线不能撤销外部效果。待处理许可只保留在内存中，重启后不重发。先核对原目标，不能借 `ctx.tools.status` 读取委托底层回执。
- 现有直接授权与逐次委托分开使用。改变已有方法的委托要求、工具目标或交付字段会影响旧客户端，须升级服务契约主版本。宏服务仍按自身声明取得直接工具权限。跨任务委托、任意多跳转交与执行后取回历史产物均未开放。

### 按精确范围记住交互委托

宿主 1.7.0 起，发起插件与服务可在 `requires.capabilities` 中同时声明 `tools.delegation.v1` 和 `tools.scopedConsent.v1`，并在同一方法上都选择 `remember: "exact"`。以下为[离线文本工具验收](../tests/windows/capability-consent-windows.mjs)的关键声明，其他服务依赖、权限、参数与结果结构仍按上节填写。

| 声明位置 | 取值 |
| --- | --- |
| 发起方 `frontend.toolDelegations.relay.save` | `{"tool":{"plugin":"offline-lines","server":"local","rawName":"unique_lines"},"deliver":["text"],"remember":"exact"}` |
| 服务 `runtimeService.contract.operations.save.delegation` | `{"toolSet":"send","remember":"exact"}` |
| 工具包 `delegatedOutputs` | `{"local/unique_lines":["text"]}` |

`send` 仍须只选择上述一个 `interactive` 工具。双方的声明必须一致。为现有方法改变委托要求时应提升服务契约主版本，或使用单独的方法。服务不能申请 `tools.remember`，也不能通过请求正文要求宿主记住许可。

用户可在宿主确认窗逐项决定。只有策略允许且工具声明本地执行时才提供记住选项。宿主按[能力授权](工具授权与迁移.md#按精确范围记住交互委托)核对安装身份、服务、方法、工具、参数摘要与交付范围，每次仍签发独立的一次性许可。没有可信确认入口时不接受此类调用。变更参数、替换工具或撤回后不能沿用旧许可。

## 原生服务协议

其他语言同样可按每行一个 UTF-8 JSON 对象通信。标准输出只写协议消息，诊断写标准错误。参考 [Rust 连接代码](../sdk/native/mod.rs)、[工具代理](../sdk/native/mcp.rs) 和 [Node.js 协议测试](../tests/contracts/service-sdk.test.mjs)。

| 消息 | 处理方式 |
| --- | --- |
| 宿主握手 | 读取 `api`、`service`、`version`、`permissions` 和按声明提供的 `taskSource`、`root`、`window`。旧协议核对后发送 `{"op":"ready","api":1,"service":"timer"}`。请求 `registration: 1` 时按[注册协议](#核对进程实际注册的能力)补充版本和注册表 |
| 调用 | 读取 `id`、`method`（如 `timer.start`）和 `params`。回复 `{"id":1,"value":...}` 或 `{"id":1,"error":{"code":"service","detail":"..."}}`。无返回数据时显式发送 `value: null`。缺失结果不能确认写入成功，`notDispatched` 仅由宿主判定 |
| 服务事件 | 发送 `{"event":"timer.elapsed","data":...}`。事件名以服务名及点号开头 |
| 原生任务 | 需确认时按[登记协议](#登记与核对任务)执行。旧上报使用字符串 `id`，例如 `{"op":"task","start":true,"id":"…","name":"倒计时","kind":"服务任务","state":"running","canStop":true}`。后续使用同一字符串，省略 `start`。旧协议不会收到登记回执，连接内每次执行须使用新的字符串。 |
| 控制与取消 | `{"control":"stop","run":"…"}` 针对一次运行。`{"cancel":1}` 针对调用 ID。两者分开处理 |
| 宿主代理 | 服务通过 `op` 和连接内唯一的 `rpc` 请求平台能力。宿主返回相同 `rpc` 与 `result` 或 `error`。`rpc` 和方法请求的 `id` 分开管理 |
| 生命周期 | 处理 `runtime.background`、声明支持时的 `runtime.resume`、`runtime.hide`、`runtime.idle` 以及按声明支持的 `runtime.quiesce`、`runtime.drain` 和 `runtime.drained` 请求。收到 `{"shutdown":true}` 或输入流关闭后释放资源并退出 |

1.0.0 起，服务自行调用 `skill` 并处理正文。宿主不再接受 `expand` 请求。旧环境权限、`environment` 名称清单和字符串形式的 `approval` 已停用。旧安装保留文件和启用偏好，可在目录查看兼容性问题、升级或卸载。更新至新协议前无法启动。旧输入、旧授权不会转换成新绑定。若升级预演发现用户独立安装且启用的包不兼容，请先更新或停用该包。默认预装不会自动接管已选择的其他服务。

Rust 服务可通过 Cargo 路径依赖 [rmt-service-sdk](../sdk/native/Cargo.toml)，无需编译工作台。调用 `connect_service(name, version)` 获取可选上下文字段。需要根目录的 v1 服务可直接使用 `connect(name)`。`listen_with_cancel(dispatch, cancel)` 将请求取消交给单独的回调，运行控制仍由 `dispatch` 按运行 ID 路由。也可以用 `listen_cancellable` 接收每个调用独立的 `Arc<AtomicBool>`。入队时传递标记，处理前和执行耗时操作时检查标记，已接受的长任务使用自己的停止控制。回调内不要阻塞读取线程等待宿主回复。
