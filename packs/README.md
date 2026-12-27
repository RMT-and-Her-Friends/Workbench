# 若梦兔预装插件与 MCP 工具包

Windows 整包在工作台程序旁的 `plugins\` 下预装 12 个独立插件。每个目录都是 [Agent Plugins 1.1.0](https://agent-plugins.org/specification) 格式，包含根目录的 `plugin.json`、`mcp.json` 和 `bin\` 下的服务程序。预装服务默认启用，可从「工具」右侧箭头打开「插件」管理。其他支持 MCP stdio 的客户端也能直接启动这些程序，无需运行若梦兔或安装专用 SDK。

| 插件内的程序（位于 `bin\`） | 提供的工具 |
| --- | --- |
| `rmt-basic.exe` | 四则运算、变量计算、本机时间、时间戳转换、日期格式化、时间加减与时间差、短等待、随机整数和随机间隔。宏流程包括次数循环、条件循环、等待条件、等待时长和等待到指定时间 |
| `rmt-data.exe` | 文本分割、提取、替换、拼接、转换及文本转数字，数组编辑、取值、查找和长度，JSON 解析与生成，以及遍历数组宏流程 |
| `rmt-conversation.exe` | 校验并返回计划、问题与选项 |
| `rmt-http.exe` | 发送 HTTP 或 HTTPS 请求，返回状态码和文本 |
| `rmt-interaction.exe` | Windows 用户输入、文件和目录选择、临时通知，工作台仅在宏中提供 |
| `rmt-files.exe` | 查询文件或目录、列目录、读写和追加文本、精确替换、搜索、查看图片、新建目录、复制、移动、重命名和移入 Windows 回收站 |
| `rmt-terminal.exe` | Windows PowerShell 命令、直接运行本机 .exe、进程检测与查询、请求关闭程序 |
| `rmt-desktop.exe` | 窗口列表、存在检查、信息查询、激活、移动、调整大小、最小化、最大化、还原、置顶、请求关闭、截图与导出、取色、找色，以及系统剪贴板的文本格式检查、文本读写和清空 |
| `rmt-input.exe` | 点击、按键、按键状态、组合键、输入文字、移动、滚轮、拖动、键鼠序列、屏幕鼠标 |
| `rmt-vision.exe` | 模板找图、单帧多模板查找、多点找色、图片与颜色及文字的组合搜索 |
| `rmt-ocr.exe` | 可用语言、文字识别、文字查找 |
| `rmt-uia.exe` | Windows 控件树、状态查询、直接调用、读写文本、勾选和选择 |

独立使用时，每个涉及窗口的包都提供 `list_windows`，请从本包获取窗口编号。工作台会将这五个入口合并，在同一对话中复用编号。

### 预装工具的宏用途

Windows 默认提供 88 项对话工具。宏动作库共 106 项，含 84 项 MCP 动作、6 项插件流程和 16 项内置动作。列出窗口、查看本地图片、执行 PowerShell 命令等对话工具没有声明为宏动作。插件提供具体操作和流程决策，工作台负责解析变量、运行分支、检查授权和响应停止。

- [窗口管理](desktop/src/desktop/management.rs)的 `window_exists` 按完整标题 `title` 或标题片段 `titleContains`、窗口类 `class` 和进程文件名 `process` 的组合查找。至少填写一项，完整标题与标题片段互斥。检查包括最小化窗口，任意一个满足全部条件即返回 `exists=true`。操作具体窗口仍需唯一定位。位置和尺寸使用屏幕物理像素，指窗口外框。移动或调整大小前先还原，尺寸变化后重新枚举。`close_window` 只发送关闭请求，应用可能提示保存或拒绝。
- `clipboard_has_text` 仅检查文本格式。它与 `window_exists`、`file_info` 都可用于「等待条件」「条件循环」和条件监测。读取正文、操作窗口、修改文件需另行调用相应工具。文件不存在时 `exists=false`，路径受限或无权访问会报错。
- [文件管理](files/src/manage.rs)要求本机绝对路径，拒绝链接和受限路径。复制和移动只处理允许的数据类型，不覆盖，不改变文件扩展名，最多 4 层、256 项、合计 64 MiB。移动限同一卷。`recycle_path` 限 Windows 上的单个受支持文件（最多 64 MiB）或空目录。
- [运行程序](terminal/src/program.rs)的 `executable` 填本机 .exe 绝对路径，`arguments` 为最多 128 项的字符串数组，默认工作目录为程序所在目录。默认独立启动，返回进程 ID，停止宏不会关闭程序。设 `wait: true` 后可传最多 4096 字节的 UTF-8 标准输入，正常结束返回退出码和标准输出、错误输出（各最多 16 KiB）。停止、超时（20 秒）或主进程退出时，作业中剩余进程会被终止。
- `process_exists` 按完整文件名或 PID 检测，`list_processes` 返回最多 256 个匹配项。把目标的 `process_id` 交给 `close_process`，插件会核对 PID、创建时间和名称，只向同一登录会话中的唯一可见主窗口发送关闭请求。`requested=true` 后仍可用进程检测确认退出。
- `key_state` 接收一个 `key`，返回当前桌面的 `pressed`。短按可能在两次采样间结束。它和进程检测、组合搜索都支持条件监测，需先允许免确认读取。
- `export_screenshot` 选择 `window_id` 或 `desktop:true`。可用 `region` 指定相对客户区或虚拟桌面左上角的范围。`destination` 为 `file` 时在 `output_path` 指定本机已有目录下的新 PNG 绝对路径，为 `clipboard` 时替换整个剪贴板。结果不含图片。
- `http_request` 接收完整 `url`，支持 GET、POST、PUT、PATCH、DELETE、HEAD 和 OPTIONS。仅 POST、PUT、PATCH 可发送 `body`。请求头 `headers` 为字符串值对象，最多 32 项、合计 16 KiB。请求和响应正文各限 64 KiB UTF-8。默认超时 10 秒，最长 20 秒。不跟随重定向，不使用环境代理，不自动携带凭据。非 2xx 返回 `ok=false`、`status` 和 `body`。停止无法撤回已发送的请求。
- [交互插件](interaction/macro.json)的两项动作默认需要授权。`request_input` 等待 1–300 秒，默认 180 秒。单选和多选提供 2–16 个不同选项，多选按选项顺序返回数组。取消或超时返回 `accepted=false`、`value=null` 和 `reason`（`cancel` 或 `timeout`）。`show_notification` 默认显示 3 秒，可用 `countdown` 显示倒计时，用 `wait` 等待通知结束。

### 同帧组合匹配

在「组合搜索」中选择窗口、本地图片或整个桌面，用「添加一项」逐个设置目标。以下 `find_combination` 参数在一张本机图片中查找三个目标，任意两项命中即返回 `found=true`。

```json
{
  "path": "D:\\图像\\界面.png",
  "minimum": 2,
  "targets": [
    {"type":"image","template_path":"D:\\图像\\图标.png"},
    {"type":"color","points":[{"dx":0,"dy":0,"color":"#FF0000"}]},
    {"type":"text","text":"确定"}
  ]
}
```

顶层 `window_id`、`path`、`desktop:true` 三选一。可用 `region` 限定共同搜索区域，用 `language` 指定已安装的 OCR 语言。`targets` 为 1–8 项，省略 `minimum` 时要求全部命中。`max_results` 限制每项返回的位置数，范围 1–32，默认 1。一个目标即使命中多处也只计一次。`count` 为命中目标数，返回的 `targets` 按输入顺序排列，`index` 从 0 开始。

### 控件树工具

`list_controls` 只需 `window_id`。按控件视图的树序返回 `controls`，`depth` 从 1 开始。最多访问 512 个节点和 32 层，超限时 `truncated` 为真，不能据此确认唯一性。插件不请求输入框的值，结果可能包含应用公开的敏感标签。密码控件及其子树不参与匹配。

除 `list_controls` 外，控件树工具还需至少指定 `automation_id` 或 `name`。可用 `control_type`、`parent_id`、`parent_name` 缩小范围。父级取最近的带 ID 或名称的祖先，不包括窗口根节点。所有条件都须精确匹配，下面的参数仅匹配目标分组中的按钮。

```json
{"window_id":"从 list_windows 获取","control_type":"Button","name":"保存","parent_id":"address"}
```

当父级仍不能区分重名控件时，可增加 `ancestors`。从窗口下一级到直属父级逐层填写，不含窗口和控件本身，最多 31 层。每层至少指定 `automation_id`、`name`、`control_type` 之一。例如 `[{"name":"订单"},{"control_type":"Pane"},{"automation_id":"bar"}]`。省略时不限制层级，空数组仅匹配窗口的直属控件。路径和原条件必须同时满足。已保存的旧定义仅可使用其原有字段，添加新字段需要确认采用新定义。

`find_control` 未找到时返回 `{"found":false}`。命中时返回 `enabled`、`offscreen`、`can_invoke`、`can_set_value` 等字段。支持相应模式时还可读取 `checked` 或 `selected`。`invoke_control` 直接调用 Invoke 模式。`set_control_value` 额外要求字符串 `value`，通过 Value 模式替换内容。调用成功表示应用接受了请求，需要确认业务结果时请再检查相关状态。

`read_control` 读取唯一控件的 `text`（最多 16384 字符），用 `source` 区分值、正文和名称（`value`、`text`、`name`）。`set_control_state` 的 `action` 可填 `check`、`uncheck`、`toggle`、`select` 或 `deselect`，要求唯一可见、已启用且支持相应操作的控件。需要重复执行时建议明确指定目标状态，避免 `toggle` 再次反转。

## 开发预装工具

- 预装名录和打包顺序共用 [bundled.json](bundled.json)。宿主在编译时嵌入这份清单。用户安装的插件沿用标准 MCP 声明，不能通过自己的清单增加宿主信任。
- 预装服务的每项工具定义都要提供顶层 `risk`。可选值为 `localRead`（本地只读）、`localCreate`（本地新增、不覆盖）、`localWrite`（本地修改）、`openWrite`（可能访问外部系统或执行程序）。共享服务入口将其转成 MCP 工具注解，缺失或拼错时拒绝启动该服务。风险声明不授予权限。
- 普通新动作使用工具标题、参数定义和临时确认预览。仅在需要宿主特例时配置清单中的 `tools`。默认策略下，`auto` 只对已列明的本地只读工具生效。可选的 `argumentKiB` 和 `timeoutSeconds` 分别调整输入上限和调用时限。`sendPreview` 提供本机预览及发送按钮文案，`receipt` 启用临时结果展示，`summaryOnly` 限制宏记录只显示摘要。涉及窗口身份、真实输入或敏感资源时仍须由宿主校验。
- 工具返回标准 MCP 错误时，可在 `_meta` 中提供 `"local.rmt/errorCode": "timeout"`。预装工具可直接返回 `ToolError::Timeout`。宿主仅识别这一超时标记，不接受插件自行声明授权或取消状态。外部工具的错误正文仍然不会传给模型。

## 扩展定位点击

本地 MCP 插件可以提供定位算法。给工具声明 `readOnlyHint: true`、`destructiveHint: false`、`openWorldHint: false`。在 `plugin.json` 的 `extensions.local.rmt.workbench.tools` 中加入声明。

```json
{
  "worker/locate": {"macro": true, "locator": {"space": "screen"}}
}
```

`screen` 返回物理屏幕坐标，支持负数。`client` 返回窗口客户区坐标。编辑器按当前范围列出兼容工具，并从工具的输入定义生成表单。插件只收到用户填写的参数，不会自动收到窗口句柄、截图或其他定位方式的结果。需要特定目标信息时请声明相应参数。

命中时返回 MCP `structuredContent`，例如 `{"found":true,"center_x":320,"center_y":180}`，坐标必须为整数。明确未命中返回 `{"found":false}`。多处命中无法区分时应报告错误。查找可能重复执行，插件应只读取信息，点击由工作台另行调用。只使用可信插件，工具注解由插件作者声明。

## 扩展定位修复

本地只读 MCP 工具可以为失败的点击提供修复建议。按上节设置只读和本地工具注解，在 `plugin.json` 的 `extensions.local.rmt.workbench.tools` 中声明工具。

```json
{
  "worker/review": {"macro": true, "repair": {"mode": "suggest"}}
}
```

输入定义中声明对象参数 `context`。用户选择插件并确认分析时，工具收到失败信息、定位范围、定位方式和用户选择读取的控件候选。截图、完整宏和控件选择器不会附带发送。

```json
{"context":{"error":"未找到控件","scope":"window","methods":[{"type":"control","label":"控件 · 提交"}],"candidates":[{"id":"C1","title":"Button · 确认提交"}]}}
```

通过 MCP `structuredContent` 返回说明和建议。每条建议使用候选中的原始 `id` 或一行 OCR 查找文字 `text`，二选一。没有合适建议时返回空数组。工作台在本地解析候选，用户可以先测试定位，再决定是否应用。

```json
{"summary":"按钮名称可能已变化","suggestions":[{"id":"C1","reason":"控件名称与原操作相符"},{"text":"确认提交","reason":"可以尝试按文字定位"}]}
```

## 扩展宏触发器

插件可以把一个本机只读工具声明为事件来源。工作台生成设置表单，按每条规则的间隔调用工具，负责授权检查、暂停、恢复和启动宏。插件自己判断哪些变化算作新事件。

在 `plugin.json` 的 `extensions.local.rmt.workbench.tools` 中按服务名和工具名声明。

```json
{
  "local/file_updated": {
    "macro": true,
    "macroOnly": true,
    "trigger": {"mode":"event","interval":1000}
  }
}
```

- MCP 工具设置 `readOnlyHint: true`、`destructiveHint: false`、`openWorldHint: false`。只信任来源可靠的插件，这些注解由插件自报。需要每次询问时，后台检测会停止并提示检查授权。
- 输入结构声明字符串 `cursor`，其余参数由用户填写固定值。工作台首次传空字符串，以后传上次返回的游标。间隔为 500–60000 毫秒，省略时默认 500 毫秒。游标不会写入宏库。
- 返回 `structuredContent`，例如 `{"cursor":"rev-27","fired":true}`。游标为 1–4096 字节的 UTF-8 字符串。请为每个新事件提供不同于上次的游标，或用新游标配合 `false` 跳过一次变化。只有游标改变且 `fired` 为真才会触发，单次采样至多启动一次。首次采样、连接或授权改变、暂停恢复及错误恢复只记录当前位置。宏忙碌期间不积压事件。宏结束后，宿主会丢弃同一宏尚未完成的事件采样，尽快用空游标重新取得当前位置。重新采样前的变化计入基线，就绪后才会接收新事件。
- 该工具只作为触发来源，不出现在宏步骤选择器。使用 `macroOnly` 还可在对话中隐藏。事件不携带可执行步骤或运行参数，宏仍使用用户在触发器里配置的参数。

**本机试用**　安装 Node.js 后，将[文件事件示例](../examples/file-events)整个目录复制到 `<home>/plugins/file-events`，刷新插件列表并信任启用。在「宏 → 触发器 → 插件事件」中填写本机测试文件的绝对路径并保存。新建或修改文件可触发宏，删除只更新游标。示例仅检查文件状态，两次检测之间的多次写入可能合并。示例默认不安装。

## 扩展宏录制

Windows 录制器支持动作映射、事件源和整理建议，可单独使用。下面是 `plugin.json` 中 `extensions.local.rmt.workbench.tools` 的内容，`worker` 对应本插件的 MCP 服务名。

```json
{
  "worker/observe": {
    "macro": true,
    "recording": {"mode": "events", "interval": 500}
  },
  "worker/review": {
    "macro": true,
    "recording": {"mode": "organize"}
  },
  "worker/save": {
    "macro": true,
    "recording": {
      "mode": "map",
      "from": "invoke_control",
      "window": "订单",
      "match": {"automation_id": "save"},
      "args": {"id": "A"}
    }
  }
}
```

**动作映射**。窗口标题等于「订单」，录制器识别到 `invoke_control`，且其参数与非空 `match` 中的每个字段完全相符时，预览可改选插件的 `save` 动作，参数为 `{"id":"A"}`。也可匹配 `click_window`、`drag_mouse`、`scroll_mouse`、`press_key` 或 `key_chord`。匹配由工作台在本机完成，插件收不到录制内容。

**插件事件源**。只使用可信的本机插件。为 `observe` 声明字符串入参 `cursor`，工具注解设为 `readOnlyHint: true`、`destructiveHint: false` 和 `openWorldHint: false`。这些是插件声明，工作台无法保证外部程序的实际行为。用户勾选后，窗口模式仅在目标窗口处于前台时轮询，整个桌面模式无需窗口。间隔默认为 500 毫秒，范围为 200 至 60000 毫秒。每次只传该来源自己的游标。

首次调用或恢复录制、重新获得焦点后，收到 `{"cursor":""}` 时应返回当前游标作为起点，此次事件会被忽略。后续调用可通过 MCP 的 `structuredContent` 返回以下内容。

```json
{"cursor":"42","events":[{"action":"save","args":{"id":"A"}}]}
```

游标应为非空字符串，最多 512 字节。游标不变时忽略事件，每批最多 64 条。动作须来自同一插件、同一服务并声明 `macro: true`，不能引用来源工具自身。仅接收符合动作参数定义的字面量对象，最多 8192 字节，不能包含工作台变量绑定。事件默认未勾选，用户可核对后插入，运行时仍需照常授权。

**整理建议**。为 `review` 声明对象入参 `context`，使用与事件源相同的本机只读注解。用户在录制预览里明确选择插件并发送后，工具才会收到以下形式的参数。

```json
{
  "context": {
    "events": [
      {"index":1,"action":"press_key","source":"input","window":"W1","gapMs":0},
      {"index":2,"action":"press_key","source":"input","window":"W1","gapMs":100}
    ],
    "candidates": [
      {"id":"key-1-2","kind":"key","start":1,"end":2,"title":"合并连续按键"}
    ]
  }
}
```

仅包含勾选项，序号从 1 开始，保留原始编号。窗口字段可缺省。屏幕鼠标动作按 `screen_mouse.move` 等形式区分。用户选择发送控件标识时，事件可包含 JSON 字符串 `control`（仅控件及父控件的标识）。选择发送完整参数时，窗口代号换成标题，`detail` 为全部动作参数的 JSON 字符串。插件不会收到关键帧。通过 MCP `structuredContent` 返回以下结构。

```json
{"summary":"连续触发同一按键","suggestions":[{"id":"key-1-2","reason":"按键和目标一致，可以合为一步。"}]}
```

摘要最多 300 字，理由最多 120 字，均须非空。按推荐顺序列出候选编号。无合适项时返回空数组。重复或未知编号、额外字段都会导致整份回复被拒绝。步骤和参数由工作台根据本地录制生成。

## 接入本地 MCP 服务

将社区插件解压到 `<home>\plugins\<文件夹>\`。Windows 的 `<home>` 默认为 `%USERPROFILE%\.rmt`，可通过 `RMT_WORKBENCH_HOME` 指定。工作台只支持 Agent Plugins 1.1.0。插件名不能与预装或其他社区插件重名，`version` 表示插件自己的版本。

例如，已有本地 MCP 服务 `bin\translate.exe` 时，在插件根目录创建 `plugin.json`。

```json
{
  "$schema": "https://agent-plugins.org/schemas/1.1.0/plugin.schema.json",
  "name": "translator",
  "displayName": "翻译",
  "version": "1.0.0"
}
```

同一目录下的 `mcp.json` 声明如何启动服务。

```json
{
  "$schema": "https://agent-plugins.org/schemas/1.1.0/mcp.schema.json",
  "mcpServers": {
    "translate": {
      "type": "stdio",
      "command": "./bin/translate.exe"
    }
  }
}
```

- 仅连接 `stdio` 服务，跳过 HTTP 服务和 hooks。可选的 `skills/<技能名>/SKILL.md` 提供技能说明。只有技能的插件可省略 `mcp.json`。
- `command` 使用 `./` 开头的插件内路径或系统 `PATH` 中的单个程序名。Windows 可直接启动 `.exe` 和 `.com`。运行 Node.js 脚本时可写 `"command": "node", "args": ["${PLUGIN_ROOT}/server.mjs"]`。脚本和运行环境需自行准备。
- 默认工作目录为插件根目录。服务通过环境变量 `PLUGIN_ROOT` 和 `PLUGIN_DATA` 获取插件根目录及持久化数据目录 `<home>\plugin-data\p-<插件名>`。在 `args` 和 `env` 的值中可使用 `${PLUGIN_ROOT}` 和 `${PLUGIN_DATA}`。可设置 `"cwd": "${PLUGIN_DATA}"` 让服务在数据目录中工作。配置文件是明文，请勿写入密钥。

点击「工具」右侧箭头，选择「刷新列表」，展开「插件」。核对来源、路径和内容后点击「信任并启用」。此选择保存在 `<home>\plugins.enabled.json`。启用会立即以当前用户权限运行服务，关闭对话工具也不会阻止服务启动。**工作台信任整个插件目录，不提供进程沙箱，也不逐一校验脚本和依赖。** 更新前请先停用插件。修改 `plugin.json`、`mcp.json` 或 `SKILL.md` 后，刷新并重新信任。

在「外部工具 · 手动选择」中勾选要提供给模型的工具。插件默认授权和单项授权均由宿主保存，插件无需修改标准清单。外部服务的 `tools/list` 可提供 MCP `annotations`。在自动判断模式下，工作台只对已信任、已勾选、声明 `readOnlyHint: true` 且 `openWorldHint: false` 的外部工具免确认。仅写入询问模式只要求明确只读。若同时声明 `destructiveHint: true`，两种模式都会询问。工具定义变化会使原有单项允许失效。

手动使用技能时，在输入框开头键入 `/插件名:技能名`，也可以在「技能 · 模型可按需读取正文，工具需单独授权」中勾选技能。读取技能无需再次确认，不会给工具授权。

## 插件自定义日志

本地 MCP 服务可以在初始化响应的 `capabilities` 中声明 `"logging": {}`，然后通过标准输出发送单行 JSON-RPC 通知。通知使用 `notifications/message`，省略 `id`，无需等待回复。例如，记录一次批处理进度。

```json
{"jsonrpc":"2.0","method":"notifications/message","params":{"level":"info","logger":"batch","data":{"message":"已完成本批转换","count":8,"elapsedMs":120}}}
```

在工作台日志中选择「插件」查看。级别 `debug`、`info`、`warning`、`error` 分别对应调试、信息、警告、错误，`notice` 归入信息，`critical`、`alert` 和 `emergency` 归入错误。实际记录受工作台日志级别设置限制。

- `logger` 可省略，最多保留 64 个字符。`data` 可用一段文字或包含 `message` 的对象，正文最多保留 320 个字符。对象还可附带数值字段 `count`、`total`、`attempt`、`elapsedMs`、`durationMs`，其余字段会被忽略。
- 工作台从当前连接确定插件名、服务名和进程号。连接上只有一次工具调用在执行时，日志可自动关联该调用的追踪标识。并发调用无法区分时不做关联。
- 仅发送必要的状态说明和统计值。请勿在正文或记录器名称中放入密码、令牌、命令行、用户输入、工具参数或返回内容。工作台会尝试遮盖常见敏感信息，但无法识别所有私密内容。普通文本和 `stderr` 不作为插件日志采集。

## 服务实例与并发

在 `plugin.json` 的 `extensions.local.rmt.workbench.services` 下按服务名配置。键名与 `mcp.json` 中的 `mcpServers` 完全一致。一个插件可以同时提供多种服务。下面的示例假设插件声明了翻译、浏览器和设备三个服务。

```json
{
  "extensions": {
    "local.rmt.workbench": {
      "services": {
        "translate": { "instance": "shared", "concurrency": 2 },
        "browser": { "instance": "isolated" },
        "device": { "instance": "exclusive" }
      }
    }
  }
}
```

| `instance` | 谁使用同一进程 | 适用场景 |
| --- | --- | --- |
| `shared`（默认） | 宏、AI 和条件监测共用常驻进程。设置 `concurrency: 1` 可让不同调用方的请求逐个执行。 | 计算、翻译、OCR |
| `isolated` | 每次宏运行、每次 AI 提问分别按需启动进程。同一次运行中的多个工具和多轮模型调用复用它，结束后释放。 | 浏览器会话、有状态脚本 |
| `exclusive` | 共用常驻进程。从首次取得使用权到本次宏或 AI 请求结束，其他调用方都需要等待，即使两步之间有空闲也不插入调用。 | 需要连续操作的设备 |

`concurrency` 是单个进程同时接收的工具调用上限，填正整数。共享和独立模式省略时工作台不额外限流，独占模式默认每次一个调用。并发上限覆盖同一服务的所有工具。等待独占权或并发空位时均可取消，每项等待最多 35 秒。工作台派发前会再次核对工具定义和权限。独占只约束通过该服务发出的调用，无法阻止其他程序操作同一硬件。

工作台启用插件和手动刷新时，会短暂启动独立服务来读取工具列表，随后关闭。服务启动时不要直接执行有副作用的业务。真正运行时，工作台再次校验工具定义。独立进程意外退出后，本次运行不会用一个空白进程继续。条件监测中，每条规则复用自己的独立进程，暂停、停用或检测失败时释放，恢复后重新建立基线。独占服务只在单次采样期间占用。

取消排队的请求不会调用工具。独占服务在调用中途被取消或超时后，工作台会关闭该连接，下次调用重新启动服务。共享服务只收到对应请求的取消通知，插件应及时停止该请求的工作。取消无法撤销已经执行的外部操作。

每次启动进程时，工作台通过环境变量提供唯一标识 `PLUGIN_INSTANCE_ID` 和临时目录 `PLUGIN_INSTANCE_DATA`，目录位于 `<home>/runtime/<实例标识>`，关闭服务时清理。将浏览器用户配置目录等临时状态放在这里。原有的 `PLUGIN_DATA` 仍由同一插件的所有实例共享，适合保存持久设置。进程隔离不限制插件对系统文件的访问。

未声明策略的服务沿用共享模式。配置无效的服务会停用并在插件详情中提示，其他有效服务仍可使用。修改清单后需刷新并重新信任社区插件。

## 声明宏动作

标准 MCP 工具照常出现在对话工具列表中。要让某个工具也出现在宏动作库，在插件根目录的 `plugin.json` 中增加以下字段。示例使用 `mcp.json` 中的服务键 `translate` 和该服务返回的工具原名 `translate_text`。

```json
{
  "extensions": {
    "local.rmt.workbench": {
      "tools": {
        "translate/translate_text": {
          "macro": true,
          "category": "翻译",
          "fieldOrder": ["text", "language"]
        }
      }
    }
  }
}
```

只需布尔值 `"macro": true` 即可加入。分类、图标、`fieldOrder` 和 `editors` 均可省略。列出的输入字段按指定顺序排列，其余字段仍会显示。用途和编辑提示留在清单里，不发给 MCP 服务，也不授予执行权限。宏动作库的可见性不改变对话中的选择或已有宏的绑定。修改后刷新插件列表，核对内容并重新信任。

启动程序、调整窗口大小等操作可能让缓存的窗口编号失效。可在工具声明中设置 `"refreshWindows": true`，使后续按窗口条件定位的步骤重新获取窗口列表。此声明不会主动枚举窗口、自动重试动作或绕过授权。下一次定位仍要求匹配结果唯一。

同时设置 `"macro":true` 和 `"macroOnly":true` 可让工作台只向宏提供该动作，对话模型无法选用。其他 MCP 客户端仍能直接发现和调用该工具。此设置不授予执行权限。

### 多行输入与条件字段

在工具声明中可用 `editors` 为字符串指定多行输入框，用 `fieldWhen` 按另一个枚举字段的值显示可选参数。例如[数据处理插件](data/macro.json)的「文本提取」仅在正则模式下要求填写表达式。

```json
{
  "editors": {"text": "multiline"},
  "fieldWhen": {"pattern": {"field": "mode", "values": ["正则"], "required": true}}
}
```

选择字段未填写时按其默认值判断。切换模式只隐藏没有值和草稿的无关字段，已有内容会保留并提示清空或切回。选择字段绑定变量时，表单保留各选项，插件须在调用时校验参数。条件必填字段应在 `inputSchema` 中声明为可选，表单提示不会取消原有必填要求。

### 分项编辑数组

[组合搜索](vision/macro.json)设置 `"editors":{"targets":"rows"}`。在工具的输入结构中将 `targets` 声明为数组，用 `items.oneOf` 列出对象类型。每种对象的 `properties.type.const` 使用唯一非空字符串，例如 `image`、`color` 或 `text`。编辑器据此显示各类型的参数表单。也可展开「编辑 JSON」直接修改数组，插件仍需自行校验。

### 在对象中插入变量绑定

可为对象字段声明 `"editors":{"variables":"bindings"}`。例如[变量计算](basic/macro.json)的表达式为 `单价 * 数量`，宏参数可写成 `{"variables":{"单价":{"$var":"宏.价格"},"数量":2},"expression":"单价 * 数量"}`。工作台先解析路径，插件只收到表达式和显式传入的值。独立 MCP 客户端直接传数字。

### 声明条件监测

适合反复调用的只读工具可同时声明监测用途。下面的条目放在 `extensions.local.rmt.workbench.tools` 对象中。MCP 工具需声明只读，成功时返回含有对应字段的结构化结果。

```json
{
  "vision/find_image": {
    "macro": true,
    "condition": { "field": "found", "equals": true },
    "trigger": { "mode": "poll", "interval": 500, "edge": "rising" }
  }
}
```

`interval` 为默认检测间隔，单位毫秒。`rising` 表示条件从不成立变为成立，`falling` 表示从成立变为不成立。用户选择并启用后才会监听。监测复用正常调用检查，需要确认或已被禁止的工具不会自动执行。返回字段缺失或类型错误时中断本次比较，恢复后的第一份有效结果只记录状态。

## 声明宏流程

在 `plugin.json` 中把 `flows` 放在 `tools` 旁边。键为 `mcp.json` 中的服务名和工具原名。标题、说明和参数来自 MCP 工具定义。工作台把该工具放到宏的「流程控制」中，对话工具列表不会展示它。

```json
{
  "extensions": {
    "local.rmt.workbench": {
      "flows": {
        "basic/repeat_count": {
          "icon": "branch",
          "loop": true,
          "branches": { "body": "重复执行" }
        }
      }
    }
  }
}
```

分支名使用 1 至 64 个字母、数字、下划线或短横线。每个分支都可以放入其他插件的动作、条件或流程。更新声明后，原有宏保留参数和分支，用户需核对变化后才能继续使用。

工具的 `inputSchema.properties` 中须声明 `"_flow": {"type":"object"}`。工作台隐藏并填写这个参数，其余参数沿用普通工具表单。首次请求示例如下。

```json
{"count":3,"_flow":{"state":null,"previous":null,"result":null}}
```

每次调用在 MCP 的 `structuredContent` 中返回一条指令。

| 返回示例 | 工作台行为 |
| --- | --- |
| `{"op":"run","branch":"body","state":1,"value":1}` | 将 `value` 绑定到用户设置的本轮变量，执行指定分支，完成后再次调用流程工具。 |
| `{"op":"wait","milliseconds":500,"state":1}` | 等待正整数毫秒后再次调用。停止宏会中断等待。 |
| `{"op":"check"}` | 仅供声明了 `probe: true` 的流程使用，执行用户选定的只读检测动作。 |
| `{"op":"done","value":3}` | 结束当前流程，将 `value` 保存到用户指定的结果变量，继续下一步。 |
| `{"op":"error","message":"输入数据有误"}` | 显示错误并停止宏。未知指令或未声明的分支也会停止宏。 |

下一次请求的 `state` 来自上次返回值。执行分支后，`previous` 为分支名，`result` 仅包含用户在「变量与回传」中为该分支指定的值。未指定时为 `null`。等待后两者均为 `null`。每轮分支有自己的局部变量。流程工具不会收到完整宏、窗口授权或其他变量表。若要传递工具输出，建议只选必需的字段。

可在流程声明中加入 `"loop": true`，让该流程支持「继续循环」和「跳出循环」。省略时，分支里的循环跳转交由最近一层声明了 `loop` 的外层循环处理。两种跳转都跳过本轮剩余动作及分支回传。

- 「继续循环」会再次调用普通循环工具，保留上次的 `state`，`previous` 为刚才的分支名，`result` 为 `null`。逐项遍历直接进入下一项。
- 「跳出循环」会直接离开该循环，结果为 `null`，工作台不会再调用该次循环的控制器。
- 「结束宏」在任何分支都能直接结束本次运行。返回值只交给工作台，流程工具不会收到该值。

工作台会在每次调用前检查插件和工具授权。允许一次只覆盖这次决策，选择「本次运行允许此工具」可覆盖同一宏接下来的决策。每个子动作仍单独检查授权。控制器可按[服务实例与并发](#服务实例与并发)配置隔离模式。

可参考[基础插件的次数循环](basic/src/main.rs)和[外部双分支测试插件](../conformance/fixtures/flows.mjs)，后者的清单与操作示例在[实机测试](../conformance/flows-windows.mjs)中。

### 逐项遍历

任何流程工具都可在 `flows` 中声明 `each: true`，同时须设置 `loop: true`，不能启用 `probe` 或配置分支回传。例如[遍历数组](data/src/array.rs)的声明如下。

```json
{"data/for_each":{"branches":{"body":"循环体"},"loop":true,"each":true}}
```

工具接收普通流程的首次 `_flow` 参数，在 `structuredContent` 中返回 `{"op":"each","branch":"body","items":["甲","乙"]}`，失败时可返回 `error`。分支必须已声明，`items` 必须是最多 4096 项的数组。只有声明了 `each` 的流程可返回该指令，且成功时只能返回该指令。

工作台只调用一次流程工具，按顺序执行指定分支。首轮变量为 `{"item":"甲","index":1,"count":2}`。子动作照常检查授权，支持断点、单步和停止。正常结束返回总项数，空数组返回 0，跳出循环返回 `null`。

### 在流程中检测条件

在某一项流程声明中加入 `"probe": true`，编辑器会让用户选择[支持轮询的只读动作](#声明条件监测)。以下片段放在 `flows` 中。

```json
{
  "basic/wait_condition": {
    "probe": true,
    "branches": { "matched": "条件成立", "timeout": "等待超时" }
  }
}
```

这类流程的 `_flow` 额外包含 `matched` 和 `elapsedMs`。首次调用时分别为 `null` 和 `0`。返回 `{"op":"check"}` 后，工作台校验检测动作与权限，对照该动作的 `condition` 判断结果。紧接着的调用会收到布尔值 `matched`，其他调用中该值为 `null`。从首次检测成功返回开始，`elapsedMs` 表示已过的毫秒数。检测错误会中断执行。

完整检测结果保存在宏执行进程中。返回 `{"op":"run","branch":"matched","useSample":true}` 可把最近一次检测结果绑定到本轮变量。返回 `{"op":"done","useSample":true}` 可把它作为流程的最终输出。流程工具默认只得到判断结果。只有用户主动在参数或分支回传中引用具体数据时，工作台才将其传给对应的工具。

## 定位与输入

找图和 OCR 支持 `window_id` 或 `path` 任选其一。图片路径须为本机 PNG 或 JPEG 的绝对路径。可传入 `region` 限定识别范围，返回值仍使用原图或窗口客户区坐标。窗口编号绑定进程、标题、尺寸等信息。若窗口变动导致编号失效，请重新列出窗口并定位。

- `find_scaled_image` 接受单个 `template_path` 和 1–8 个 `scales`，例如 `[0.75,1,1.25]`。倍率范围为 0.25–4。按顺序对模板做最近邻缩放，重复的像素尺寸只查一次，所有倍率共用一次取帧和 25 秒搜索预算。不同倍率的同一目标会合并，命中时返回 `scale`，`matches` 中也保留各命中倍率。原尺寸查找继续使用 `find_image`。
- `find_image` 使用 `template_path` 指定原尺寸模板。`tolerance` 控制每个颜色分量的容差，默认 8。`similarity` 是满足容差的像素比例下限，默认 1。忽略完全透明的模板像素。`max_results` 控制结果上限，默认 1，最多 32。`find_images` 接受 `template_paths` 数组，返回的 `targets` 按模板顺序排列，`index` 从 0 开始。
- `find_color_pattern` 使用相对锚点的偏移和颜色。例如 `{"points":[{"dx":0,"dy":0,"color":"#FFD700"},{"dx":-1,"dy":0,"color":"#FF4500"}],"window_id":"替换为实际编号"}`。
- `list_ocr_languages` 列出可用语言。`read_text` 返回文字和行框。`find_text` 按 `text` 逐行查找，`regex` 和 `case_sensitive` 默认关闭。指定 `language` 时需有对应系统 OCR 语言组件。无语言组件时其他服务仍可用。
- 已命中的图像或文字可从 `matches` 中读取 `center_x`、`center_y`。先核对位置，再将其作为 `click_window` 的 `x`、`y`。未命中时没有可用的点击位置。

`screen_mouse` 直接使用虚拟桌面的物理像素坐标，无需列出窗口，不接收 `window_id`。坐标可为负数，起点和终点必须位于实际显示器内。使用 Windows 系统光标和 SendInput，独立于窗口输入的驱动设置。此工具会操作屏幕当前显示的内容，请在回放前核对显示器布局。支持以下参数。

| action | 必填参数 | 可选参数 |
| --- | --- | --- |
| `move` | x、y | 无 |
| `click` | x、y | button、duration_ms |
| `drag` | x、y、to_x、to_y | button、duration_ms |
| `scroll` | x、y、steps | axis |

轨迹工具接收 `events`。窗口键鼠轨迹 `input_track` 仅支持前台 SendInput，坐标相对窗口客户区。屏幕鼠标轨迹 `screen_track` 使用屏幕物理坐标，不接收窗口、模式、驱动或键盘事件。鼠标事件有 `button_down`、`button_up`、`move`、`scroll`。按下和松开要配对，键盘和鼠标合计最多同时按住 4 个键。每段 1–512 个事件，滚动格数计入 1024 次操作预算。时间从 0 毫秒开始，按非递减顺序排列，最长 10 秒。例如，以下参数按住 Shift 拖动鼠标。

```json
{
  "window_id": "目标窗口编号",
  "mode": "foreground",
  "backend": "sendinput",
  "events": [
    {"at_ms":0,"action":"key_down","key":"Shift"},
    {"at_ms":20,"action":"button_down","button":"left","x":10,"y":20},
    {"at_ms":100,"action":"move","x":45,"y":28},
    {"at_ms":180,"action":"button_up","button":"left","x":70,"y":60},
    {"at_ms":210,"action":"key_up","key":"Shift"}
  ]
}
```

`input_sequence` 可将同一窗口内的多个操作合并成一次调用。每步的 `action` 使用窗口键鼠工具名，另支持 `wait`。下面的示例将鼠标移动到目标位置，点击后输入文字。

```json
{
  "window_id": "替换为实际编号",
  "steps": [
    {"action": "click_window", "x": 80, "y": 80},
    {"action": "wait", "milliseconds": 100},
    {"action": "type_text", "text": "若梦兔"}
  ]
}
```

每次序列最多 64 步，最多 1024 次操作，指定等待和动作时长之和不超过 10 秒。按住和释放在同一次调用中完成。前台失焦、出错或收到取消请求时会尝试通过原输入方式释放已按下的键和鼠标按钮，强行结束进程无法保证释放。

### 前后台与驱动配置

`rmt-input` 的八项常规窗口输入工具共用可选参数 `mode` 和 `backend`。`input_sequence` 只在最外层设置一次，不能在中途切换目标、模式或驱动。下例在后台向指定窗口发送一次 A 键。

```json
{"window_id":"替换为实际编号","mode":"background","key":"A"}
```

| `mode` | `backend` | 行为和限制 |
| --- | --- | --- |
| `foreground` | `sendinput` | 默认前台方式，支持组合键和单行 Unicode 文本 |
| `foreground` | `windows_event` | 使用 Windows 的 `keybd_event` 和 `mouse_event`，支持按键、组合键和鼠标，不支持 `type_text` |
| `foreground` | `ahi`、`viiper` | 需本机手动配置，支持设备按键、组合键和鼠标，不支持 `type_text` |
| `background` | `window_message` | 通过 `PostMessageW` 投递按键、文本和鼠标消息，不支持组合键。相对或平滑移动要在同一序列中先指定起点 |

省略 `mode` 时使用本机默认值。省略 `backend` 或传入 `auto` 时，前台使用本机的 `foreground_backend`，后台固定为 `window_message`。组合不兼容、设备不可用或执行失败都会报错，不会改用其他方式或重发动作。前台输入文本时，若默认驱动不支持，请明确指定 `backend` 为 `sendinput`。除 AHI 通过设备定位外，前台指针定位使用 `SetCursorPos`，包括 VIIPER 的纯移动操作。

后台目标可以被遮挡，必须可见且未最小化。工具不主动激活目标，也不移动系统指针。部分应用可能忽略消息或自行激活，检测到后台目标切到前台后会停止后续操作。结果会返回 `mode`、实际 `backend` 和 `verified: false`。后台的 `delivery: "posted"` 仅说明消息已投递。判断业务是否成功还需要检查目标应用的状态。

工作台读取 `%USERPROFILE%\.rmt\rmt-input.json`，自定义数据目录时读取 `RMT_WORKBENCH_HOME` 下的同名文件。独立客户端可将键鼠服务的环境变量 `RMT_INPUT_CONFIG` 指向配置文件的绝对路径。配置文件使用 UTF-8，修改后重启键鼠服务或工作台。缺少文件时使用以下默认值，文件格式或设备编号错误时拒绝输入。

```json
{
  "mode": "foreground",
  "foreground_backend": "sendinput"
}
```

输入服务每条连接复用一个独立执行进程。连接断开时取消后续动作，用原后端释放已按下的键。执行进程自身异常退出时，存活的服务只对 SendInput 已确认按下、仍处于按下状态且尚未尝试释放的长按键或鼠标按钮做恢复。两个进程同时结束、驱动崩溃或系统调用结果未知时，无法保证释放。请避免在动作期间操作相同的键。

可选驱动默认关闭。程序不会安装驱动、启动外部服务或从工具参数加载 DLL。只在已准备好依赖的机器上添加对应字段。

- **AHI** 使用 Interception 的输出接口。需另行安装驱动，把与程序架构匹配的 DLL 放在键鼠插件的 `bin\drivers\ahi\interception.dll`。整包中的完整相对路径为 `plugins\rmt-input\bin\drivers\ahi\interception.dll`。例如添加 `"ahi": {"keyboard": 1, "mouse": 11}`，使用前请换成本机实际设备编号。键盘范围 1–10，鼠标范围 11–20，可只配置其中一项。重新插拔后需复核编号。
- **VIIPER** 需本机已运行 VIIPER 服务并具备 USB/IP 挂载环境。添加 `"viiper": true` 后可选择此方式。服务地址固定为 `127.0.0.1:3242`。需要虚拟设备时按次创建专用总线，结束时尝试清理。若中途断线或无法确认归属，可能留下未清理的总线。

## 在其他客户端中使用

例如将基础插件解压到 `C:\Tools\RMT\rmt-basic\` 后，在其他客户端中添加 stdio 服务，将启动程序设为 `C:\Tools\RMT\rmt-basic\bin\rmt-basic.exe`，参数留空。

连接后通过 `tools/list` 获取当前参数定义。调用 `calculate` 时可传入 `{"expression":"(2+3)*4"}`，`structuredContent` 返回 `{"value":20}`。工具也提供文本结果，图片使用独立的 PNG 内容块。找色结果 `found=false` 表示已完成搜索，执行失败则检查 `isError` 或协议错误。

工具服务以客户端账户权限运行。**请在客户端设置调用授权，尤其是文件、终端和真实键鼠输入。** PowerShell 可访问当前账户有权访问的文件与网络。取消无法撤销已发生的操作。其他客户端需要自行显示计划、收集用户对 `ask_user` 的回答，并控制结果是否发送给模型。按窗口定位的操作先调用 `list_windows`，使用当前连接返回的临时窗口编号。其他客户端使用前台输入前请手动将目标置于前台，窗口变化后请重新定位。

## 独立构建与更新

在源码仓库根目录执行 `npm run build` 或 `npm run build:release`，分别在 `target\debug\plugins\` 或 `target\release\plugins\` 组装预装插件。版本来自各自的 `Cargo.toml`。已有完整构建时，可单独编译某项服务再重新组装，例如更新发布版文件插件。

```powershell
cargo build --locked --release -p rmt-files
node tools/stage-plugins.mjs --release
```

`npm run package:windows` 在 `dist\` 下生成整包，在 `dist\plugins\` 下为每个预装插件生成独立 ZIP。独立 ZIP 根目录包含 `plugin.json`、`mcp.json`、`bin\<程序名>.exe` 和本说明。打包仅收录指定文件，不包含第三方插件、可选驱动和本机数据。

单独更新预装插件时，请确认来源、系统和架构匹配，退出使用它的客户端，将原插件目录备份到 `plugins\` 以外。将新 ZIP 解压到工作台的同名插件目录，例如 `plugins\rmt-input\`，确保 `plugin.json` 就在这一层。使用 AHI 时需另行放回已核对的 DLL。重启后检查「插件」中的版本和「MCP 工具包」中的连接状态。需要回退时退出工作台并还原备份目录。

服务使用 [MCP 工具协议](https://modelcontextprotocol.io/specification/latest/server/tools)，第三方服务可自行选择实现语言和 SDK。
