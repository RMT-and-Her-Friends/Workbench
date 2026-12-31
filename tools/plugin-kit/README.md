# 若梦兔插件开发工具包

在 Windows 上解压，使用 Node.js 22 以上版本和系统 tar.exe。无需安装 npm 依赖、宿主源码、模型或 Agent。用任意编辑器打开目录。以下命令在工具包根目录运行。

```powershell
node rmt.mjs init ../meter tasks
node rmt.mjs check ../meter
node rmt.mjs docs tasks.summary
```

编辑 ../meter/plugin.json，把 displayName 改为「我的任务计数」，version 改为 1.0.1。进入项目目录，执行 `node ../kit/rmt.mjs pack`（假设解压目录名为 kit），得到 task-meter-1.0.1.zip。在隔离工作台通过「插件 → 从本地安装」选择 ZIP，核对标识、版本、标题及权限。检查通过仅代表静态结构，加载、激活和任务变化需要另外验证。

## 真实试运行与重载

Windows 完整版 1.1.0 内含独立工作台，需要 WebView2。仅使用可信来源的工具包。基础版 1.0.0 保留创建、检查和打包。

```powershell
node rmt.mjs trial ../meter
node rmt.mjs trial ../meter/task-meter-1.0.1.zip examples/blank
```

分别演示目录和 ZIP。每条命令单独运行，后续参数为明确选择的测试依赖，每次合计最多 8 个普通界面项目或 ZIP。不会运行 npm 安装脚本或系统安装器。工作区、临时存储、任务摘要以外的权限以及本机程序、外部运行环境不自动批准。每轮使用新安装、独立资料和 WebView2 缓存，不提供操作系统级隔离。

修改后按回车，旧工作台结束后会重新加载全部项目，临时数据随之重置。输入 q 回车退出。检查受阻时先修正文件，原试运行仍可用。加载受阻请核对清单、依赖与权限，激活失败请核对 main.js 的 activate(ctx)。按 session 区分各轮回执，loaded 表示实际加载，stage 表示激活结果，mounts 与 subscriptions 统计启动完成时的挂载和任务订阅。始终可单独执行 check 和 pack。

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

pack 仅交付普通界面插件。固定包含 plugin.json、main.js，另取 frontend.modules 明列的同级 JS、layout 对应的 layout.html 和可选 style.css、window 对应的 window.html。单文件上限 1 MiB，界面合计 4 MiB。再次打包同版本会覆盖同名 ZIP。请先核对 check 的 files，勿在交付脚本或清单中写凭据。测试资料、日志和开发历史放在交付清单之外。服务、工具和宏动作在此版本仅做声明检查。
