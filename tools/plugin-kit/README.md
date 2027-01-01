# 若梦兔插件开发工具包

在 Windows 上解压，使用 Node.js 22 以上版本和系统 tar.exe。简单 JavaScript 模板无需安装 npm 依赖。TypeScript 模板单独安装构建依赖。两种方式都不需要宿主源码、模型或 Agent。用任意编辑器打开目录。以下命令在工具包根目录运行。

```powershell
node rmt.mjs init ../meter tasks
node rmt.mjs check ../meter
node rmt.mjs docs tasks.summary
```

编辑 ../meter/plugin.json，把 displayName 改为「我的任务计数」，version 改为 1.0.1。进入项目目录，执行 `node ../kit/rmt.mjs pack`（假设解压目录名为 kit），得到 task-meter-1.0.1.zip。在隔离工作台通过「插件 → 从本地安装」选择 ZIP，核对标识、版本、标题及权限。检查通过仅代表静态结构，加载、激活和任务变化需要另外验证。

## 真实试运行与重载

Windows 完整版 1.7.0 内含独立工作台，需要 WebView2。仅使用可信来源的工具包。基础版 1.7.0 保留创建、检查和打包。

```powershell
node rmt.mjs trial ../meter
node rmt.mjs trial ../meter/task-meter-1.0.1.zip examples/blank
```

任务计数插件激活后，点击试运行窗口的「启动两项计时」。两项任务分别在 4 秒和 8 秒后结束，可在标题栏核对 0 → 2 → 1 → 0。

分别演示目录和 ZIP。每条命令单独运行，后续参数为明确选择的测试依赖，每次合计最多 8 个普通界面项目或 ZIP。不会运行 npm 安装脚本或系统安装器。工作区、临时存储、任务摘要以外的权限以及本机程序、外部运行环境不自动批准。每轮使用新安装、独立资料和 WebView2 缓存，不提供操作系统级隔离。

修改后按回车，旧工作台结束后会重新加载全部项目，临时数据随之重置。输入 q 回车退出。检查受阻时先修正文件，原试运行仍可用。加载受阻请核对清单、依赖与权限，激活失败请核对 main.js 的 activate(ctx)。按 session 区分各轮回执，loaded 表示实际加载，stage 表示激活结果，mounts 与 subscriptions 统计启动完成时的挂载和任务订阅。始终可单独执行 check 和 pack。

## 接续任务计数源码

Windows 完整包可执行 `node rmt.mjs --json checkpoint ../meter` 保留当前源码。对双文件 task-meter 目录执行 `--json trial`，首个输入激活成功时也会尝试保留检查点。回执的 checkpoint 包含编号、修订和可选的 Git 提交。若为 null，说明本次未能保留，请核对文件是否又发生修改。ZIP、额外测试依赖和其他模板不自动建立检查点。

把完整目录交给工作台的「插件开发 Agent」打开，即可比较和恢复。只交接源码，不传递授权。检查点按目录路径保存在当前账户的本地资料中，Git 不可用时保留快照。恢复前先保留本地修改。手动接续仍可使用 check、trial 和 pack。

## TypeScript 工作区与自定义页面

在工具包目录执行，项目目录须为空。以下两个例子都可以单独使用。

```powershell
node rmt.mjs init ../board typed
npm --prefix ../board ci --ignore-scripts
npm --prefix ../board run build
npm --prefix ../board test
node rmt.mjs check ../board/dist
node rmt.mjs pack ../board/dist

node rmt.mjs init ../note custom
node rmt.mjs pack ../note
```

阅读清单的入口在 `src/main.ts`，类型在 `plugin.d.ts`。示例把本地数据逻辑放在 `services/`，初始书目放在 `assets/`，页面和可选组件放在 `ui/`，构建结果测试放在 `tests/`。这里的服务只是浏览器模块，不启动本机进程。示例使用会话内数据，停用后会重置。工作台活动任务数使用 `tasks.summary`。移除这项功能时请同时删除订阅、清理函数中的退订调用和清单权限。

构建先做 TypeScript 严格检查，再用 esbuild 将代码、JSON 和浏览器依赖 nanoid 合并到 `dist/main.js`，保留依赖许可。需要第三方库时，在项目中核对依赖、许可和安装脚本，更新锁文件后重新构建。请选用适合浏览器的模块，避免外部脚本、动态下载或 Node 内置模块。只对构建后的 dist 执行检查、打包和试运行。使用完整版可执行 `node rmt.mjs trial ../board/dist/reading-board-1.0.0.zip`。

专注便签使用自己的 HTML、CSS 和 JavaScript，不引用组件库。两个工作区都在隔离页面内运行。安装到默认工作台 1.14.0 后，可从标题栏切换浅色和深色。自定义页面可用 `color-scheme:light dark` 和 `light-dark()` 跟随主题，或使用 `prefers-color-scheme`。

用户安装这两个包无需另装 Node.js。对确实需要 Node.js 的本机脚本，在 `extensions["local.rmt.workbench"].requires.runtime` 声明版本，例如 `{"node":">=22"}`。缺少合适版本时，依赖它的脚本服务与工具无法启动。按安装预览提示检查 PATH 并重启。其他语言的本机程序应自行随包交付所需运行支持。

## 离线文本工具

在工具包根目录执行以下命令。项目可以放在仓库外，模板无需 npm 安装。

```powershell
node rmt.mjs init ../lines tool
node rmt.mjs check ../lines
node rmt.mjs --json capabilities ../lines
node rmt.mjs pack ../lines
```

编辑 `plugin.json` 的 `contributes.tools` 和 `main.mjs` 中的 `activate(ctx)`。用 `ctx.tools.register('unique_lines', ({text}) => ...)` 注册与声明同名的函数。模板按行去除首尾空白和空行，以首次出现的顺序去重。处理函数可返回字符串或含 `content` 的工具结果，也可返回 Promise。SDK 负责 stdio 通信、常用顶层字段的必填、类型、额外字段和字符串长度检查，以及错误响应。复杂约束由处理函数检查。标准输出留给协议。

异步处理函数从第二个参数 `{signal}` 取得本次调用的取消信号，请把它传给支持取消的操作。取消后 SDK 丢弃迟到的结果。连接关闭时 `ctx.signal` 和仍在执行的调用都会收到中止信号。用 `ctx.onDispose(fn)` 或从 `activate` 返回清理函数释放资源。取消需要代码配合，无法中断同步循环。类型见 [ToolContext](plugin.d.ts)。

ZIP 固定收录 `plugin.json`、`mcp.json`、`main.mjs`、`rmt-tool.mjs`、`plugin.mjs`、`tasks.mjs`、`LICENSE`，每个文件最多 1 MiB。保留模板的启动配置和 SDK。可使用 `node:` 内置模块。其他依赖请先合并进 `main.mjs` 并保留许可，`node_modules` 和其他本地文件不会打包。运行端另装 Node.js 22 或以上版本，确保工作台能从 PATH 找到 node。

`--json check` 将声明的工具列为 `unauthorized`，`checked` 与 `execution: "notRun"` 表示只做了结构检查。仅运行时发现的工具显示 `discovery: "unknown"`。`trial` 不批准本机工具。请在独立的测试工作台通过「插件 → 从本地安装」选择 `offline-lines-1.0.0.zip`，核对来源、摘要和声明后确认启用。将视图调用设为「每次询问」，在「扩展 → 离线去重」分三行输入甲、乙、甲，拒绝调用应无结果，再允许一次应只得到甲、乙两行。

只提供工具时，移除模板的 `views` 和 `requires.capabilities`，保留 `requires.runtime`。服务键 `local`、工具名 `unique_lines`、输入 `{text}` 和文本输出保持一致时，替换处理函数无需改动调用方。发布新实现时更新版本，重新核对来源与调用授权。

## 服务提供方与消费方

`examples/meter.json` 是一份公开契约。两个模板从它生成各自的清单。发布者为 `sample.lab`，契约标识和服务名均为 `meter`，主版本为 1。`read` 接受空对象并返回字符串，需要 `meter.read`。这项示例约定每次成功返回非空读数，例如 `north-1`。

```powershell
node rmt.mjs init ../north service-provider
node rmt.mjs init ../south service-provider
node rmt.mjs init ../left service-client
node rmt.mjs init ../right service-client
```

保留 north、left 的默认包名。把 south 和 right 的 `plugin.json` 中的 `name` 分别改成 `meter-south`、`meter-right`，同时修改显示名称。将 `south/main.mjs` 中的 `'north'` 改成 `'south'`。两份消费方的 `main.js` 保持相同。

```powershell
node rmt.mjs check ../north
node rmt.mjs --json capabilities ../left ../right ../north ../south
node rmt.mjs pack ../north
node rmt.mjs pack ../south
node rmt.mjs pack ../left
node rmt.mjs pack ../right
```

1. **契约声明**　`contracts.provides` 和 `contracts.needs` 来自清单。`dependencies[].candidates` 按服务、发布者、契约标识、主版本、所需操作和声明权限筛选。`missing` 表示所选目录中找不到匹配项。候选仍是 `unauthorized`，`binding: "unknown"` 表示没有查询安装环境。`trial` 不启动本机服务。
2. **结构核对**　`check` 核对声明、入口和静态模块链接，`checked`、`execution: "notRun"` 表示尚未调用。在隔离工作台从本地安装四个 ZIP。信任并启用两份提供方，暂不启用消费方。在插件中心分别打开左、右消费方的「服务提供方」，选择北侧、南侧安装并确认。再启用两个消费方。标题栏按钮的提示显示实际安装修订和已核对的注册结构。
3. **调用验证**　分别点击标题栏的读取按钮，核对「读取已验证」及 `north-1`、`south-1`。验证只覆盖该安装修订的本次 `read`。停用北侧，左侧入口应消失，右侧仍可读。请从插件中心「服务提供方」核对旧选择。重新启用原安装可恢复原绑定，安装新修订后须核对权限并重新选择。改绑前停用相应消费方，原任务仍由原实现收尾。

提供方 ZIP 只含 `plugin.json`、`server.mjs`、`main.mjs`、`service.mjs` 和 `LICENSE`。编写业务逻辑用 `activate(ctx)` 和 `ctx.register`，保留启动器。Node.js 22+ 须另装并加入 PATH，SDK 随包提供。消费方仅含 `plugin.json` 和 `main.js`，使用工作台界面 SDK 和 WebView2。Rust、C++ 等实现可按公开协议提供 `bin/名称.exe` 并准备相应运行库，独立打包。此模板只打包 Node 服务。

## 在宏中替换标签动作

准备 Node.js 22+ 和带宏编辑器、宏服务的隔离工作台。在工具包根目录执行，两个工程均使用公开工具 SDK。

```powershell
node rmt.mjs init ../plain action
node rmt.mjs init ../compact action-alt
node rmt.mjs check ../plain
node rmt.mjs check ../compact
node rmt.mjs compare-actions ../plain ../compact
node rmt.mjs pack ../plain
node rmt.mjs pack ../compact
```

两份 `plugin.json` 在 `contributes.tools` 中声明 `label` 的 `inputSchema` 和 `outputSchema`。`toolMetadata["local.rmt.actions.v1"]["local/label"]` 设定动作分类、字段顺序及 `actionContract`。`main.mjs` 注册实现，返回可读的 `content` 和含 `value`、`source` 的 `structuredContent`。服务键为 `local`，声明的契约为 `sample.lab / text/label` v1。

| 示例 | 语义 | 文本长度 | 声明用途 |
| --- | --- | --- | --- |
| `label-text` 1.0.0 | 原样保留文本，添加前缀 | 1 至 120 个字符 | 自动化 |
| `label-compact` 1.1.0 | 去除文本首尾空白，再添加前缀 | 1 至 80 个字符 | 自动化、视图 |

1. 安装并启用两份 ZIP，在宏中添加「原样标签」。填写前缀和文本，把输出保存到变量 `answer`。运行时按提示核对授权，读取 `answer.value` 和 `answer.source`。
2. 在「扩展 → 标签动作迁移对照」核对上表两个示例版本和参数差异。此页随替代包提供，单独试用只运行替代工具，不切换宏。复制模板修改后，请更新或移除示例对照页，用 `compare-actions` 重新比较两个工程。
3. 展开步骤的「执行提供方与参数来源」，选择目标展开预览。关上预览即保留原绑定。编辑过参数时先保存，收起步骤后重新展开，核对最新预览。确认切换前检查参数长度和空白处理规则。点击「确认切换本步骤」后保存，重新核对目标及授权。视图的试用许可不授予宏调用权限。
4. 可先停用、卸载原包并重新打开宏。核对工具不可用提示、离线声明和原始参数。快照只用于编辑，不能恢复授权。缺少可核实的快照时保留参数，先核对来源。已启动的同步调用保持启动时的选择。

`compare-actions` 只读取两个各含一项标准动作的工程，检查声明并比较版本、语义、参数、输出、可用范围和效果提示。`--json` 返回项目修订、`sameContract` 和变化项 `changes`，不输出参数值或描述正文。不同发布者、标识或主版本不能直接切换。清单相同也须单独实测行为与授权。

## 工程和模板

init 只写空目录，可选 tasks 任务计数、counter 轻计数、note 随手记、blank 空白工作区。examples 下各有一份源码，check 可直接打开已有目录并列出贡献。examples/task-demo 展示 Node 工具注册，含 SDK，示例许可见 examples/LICENSE，SDK 许可见 LICENSE。
plugin.d.ts 提供模板用到的清单和上下文类型。例如在 activate 前写 `/** @param {import('../kit/plugin').Context} ctx */`，无需编译。

## plugin.json 清单规则

沿用示例的 $schema。name 是小写字母开头的标识，允许小写字母、数字、短横线和下划线，最多 63 字符。displayName 是插件标题，version 使用三段数字。以下字段均在 extensions["local.rmt.workbench"] 中。
- requires.host 声明宿主版本范围，requires.capabilities 列出所需能力。任务计数需要 sdk.workbench.v1 和 tasks.v1。
- frontend.api 为 1，frontend.permissions 为权限数组，frontend.views 为挂载位置。标题栏使用 titlebar。main.js 导出 activate(ctx)，静态导入仅用 ./文件名.js。check 核对模块链接，不执行代码或核对处理函数行为。
- tasks.summary 可读取跨来源的任务名称、进度和控制摘要。ctx.tasks.subscribe 接收 active 列表。模板只显示数量，不申请 tasks.control。可选 tasks.navigation 服务缺失时点击按钮显示提示。
- 命令 frontend.commands 形如 [{"id":"tasks.open"}]，菜单 frontend.menus 形如 ["tasks.toolbar"]，同类标识不得重复。
- 工作区需 frontend.layout 为 true、workspace 权限、frontend.workspace.title、layout.html，template 的 data-view 对应 frontend.views。theme 和 setup 脚本须列入 frontend.modules。
- 界面服务 frontend.provides、必需依赖 requiresServices 和可选依赖 uses 都按名称映射正整数主版本。后台服务 runtimeService 需要 api 为 1、provides 和 script 或 executable 入口。
- 工具 contributes.tools 声明 name 与 inputSchema（type 为 object），mcp.json 声明 mcpServers 和入口。仅运行时发现的工具标记为待核对。
- 宏动作 toolMetadata["local.rmt.actions.v1"] 以 服务键/工具名 为键，例如 {"local/start_demo":{"macro":true,"category":"任务"}}。声明 mcp.metadata.v1 能力。动作参数和行为由宏服务核对。

## 打包边界

pack 支持普通界面插件（含 service-client）、tool、action、action-alt 和 service-provider 模板。普通界面插件固定包含 plugin.json、main.js，另取 frontend.modules 明列的同级 JS、layout 对应的 layout.html 和可选 style.css、window 对应的 window.html。单文件上限 1 MiB，界面合计 4 MiB。再次打包同版本会覆盖同名 ZIP。请先核对 check 的 files，勿在交付脚本或清单中写凭据。测试资料、日志和开发历史放在交付清单之外。两个宏动作模板与 tool 使用相同的七个交付文件。其他服务和自定义 MCP 启动配置仅做声明检查。

## 外部 Agent 与结构化输出

随包提供 [开发 Skill](SKILL.md)，无需内置 Agent 或 MCP。使用 `node rmt.mjs --json <命令> ...`。init、check、pack、docs、capabilities、compare-actions 各输出一行 JSON。trial 每轮一行，保持 stdin 打开，空行重载，q 换行或 EOF 退出。退出码按末次结果，0 成功、2 blocked、3 unknown。失败看 phase，包括 check、authorize、pack、runner、load、activate、response 和 shutdown。

`node rmt.mjs --json capabilities ../meter ../kit/examples/task-demo` 只读取指定项目的声明。available 表示在试运行允许范围内，仍须由宿主检查包并实际加载。unauthorized 表示超出范围。普通界面依赖按服务名和主版本匹配，显式服务契约另按上文筛选。没有候选为 missing，有允许的候选但未核实绑定为 unbound，不推定提供方。工具和宏动作仅列静态标识，运行时发现为 unknown。不会启动本机服务或枚举用户已安装的插件。

check 的 checked 只证明结构通过。目录 revision 是本次检查读取的文件名与内容摘要清单的 SHA-256，未覆盖外部运行时或未读取的文件。检查失败时 partial 表示只记录已读部分，无法解析的标识和版本会省略。pack 返回 file 和 sha256。trial 的 inputs 按输入顺序记录修订，ZIP 修订为包字节 SHA-256。attemptId 标识重载请求，session 标识实际会话。分别核对 plugins[].loaded、activated 和 calls。tasks.subscribe 成功只表示现场存在订阅。诊断省略路径、标题、正文、参数与原始异常。界面内容、截图、外发分别禁用，试运行权限不授予这些操作。
