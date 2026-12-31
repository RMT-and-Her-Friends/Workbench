# 若梦兔预装插件与 MCP 工具包

Windows 整包的第三方软件声明附在本文末尾，包含工作台、更新器和预装插件的依赖版本、源码下载地址和许可原文。单独下载的官方原生插件请查看包内的 `THIRD-PARTY-NOTICES.txt`。

本目录统一存放插件源码，也包含供多个原生插件共享的 Rust 库。独立开发的界面和脚本插件可放在 `packs/examples/<目录名>/`，无需加入 Cargo 工作区或预装清单。根工作区按目录发现 `packs/*` 的 Rust 包，新增非 Rust 一级目录时需要在 Cargo 的 `exclude` 中排除。只有随本体发布的插件才需要在 [bundled.json](bundled.json)（MCP 工具）、[services.json](services.json)（原生业务服务）或 [frontend.json](frontend.json)（界面 ZIP）中登记。开发构建和本地离线包统一使用 `plugins/` 目录，目录中的其他插件不会自动获得预装权限。

[默认工作台](workbench/)、[宏](macro/)、[AI 对话](chat/)、[任务中心](task-center/)和[桌面灵动岛](island/)通过 [frontend.json](frontend.json) 指定随包文件，附加脚本和样式由各插件的 `plugin.json` 声明。运行 `npm run build` 后，五个独立 ZIP 和原生插件都在 `target/debug/plugins/`。

[默认工作台](workbench/)、[宏服务](macro-service/)和 [AI 服务](ai-service/)分别放在程序旁的 `plugins/rmt-workbench-ui.zip`、`plugins/rmt-macro-service/` 和 `plugins/rmt-ai-service/`。两个服务目录用于随包交付。宿主核对内容后，将服务安装到用户数据目录下的 `plugins/`，和单独安装的服务使用相同的启停、更新、回退与卸载流程。`macro` 与 `ai` 可由其他插件提供，见[服务插件 SDK](../docs/服务插件SDK.md)。独立的[构建与测试插件](build-test/)和[示例](examples/)不预装。使用说明见[平台架构验收](../docs/平台架构验收.md)。

Windows 整包还预装 12 个 MCP 工具插件。每个目录都是 [Agent Plugins 1.1.0](https://agent-plugins.org/specification) 格式，包含根目录的 `plugin.json`、`mcp.json` 和 `bin\` 下的服务程序。首次启动或预装服务更新时，需在本机核对运行范围。取消后可从「工具」右侧箭头打开「插件」管理，逐项选择。其他支持 MCP stdio 的客户端也能直接启动这些程序，无需运行若梦兔或安装专用 SDK。

工作台整包只在主程序目录提供一份 VC 运行库。工作台启动插件时会把该目录加入子进程的 `PATH`，不修改系统环境变量。独立插件包不重复携带这些 DLL。通过其他 MCP 客户端单独运行时，需要系统已安装对应架构的 VC 运行库，或由该客户端提供运行库路径。

| 插件内的程序（位于 `bin\`） | 提供的工具 |
| --- | --- |
| `rmt-basic.exe` | 四则运算、变量计算、本机时间、时间戳转换、日期格式化、时间加减与时间差、短等待、随机整数和随机间隔。宏流程包括次数循环、条件循环、等待条件、等待时长和等待到指定时间 |
| `rmt-data.exe` | 文本分割、提取、替换、拼接、转换及文本转数字，数组编辑、取值、查找和长度，JSON 解析与生成，以及遍历数组宏流程 |
| `rmt-conversation.exe` | 校验并返回计划、问题与选项 |
| `rmt-http.exe` | 发送 HTTP 或 HTTPS 请求，返回状态码和文本 |
| `rmt-interaction.exe` | Windows 用户输入、文件和目录选择、临时通知，仅向自动化、录制和监测通道开放 |
| `rmt-files.exe` | 查询文件或目录、列目录、读写和追加文本、精确替换、搜索、查看图片、新建目录、复制、移动、重命名和移入 Windows 回收站 |
| `rmt-terminal.exe` | Windows PowerShell 命令、直接运行本机 .exe、进程检测与查询、请求关闭程序 |
| `rmt-desktop.exe` | 窗口列表、存在检查、信息查询、激活、移动、调整大小、最小化、最大化、还原、置顶、请求关闭、截图与导出、取色、找色，以及系统剪贴板的文本格式检查、文本读写和清空 |
| `rmt-input.exe` | 点击、按键、按键状态、组合键、输入文字、移动、滚轮、拖动、键鼠序列、屏幕鼠标 |
| `rmt-vision.exe` | 模板找图、单帧多模板查找、多点找色、图片与颜色及文字的组合搜索 |
| `rmt-ocr.exe` | 可用语言、文字识别、文字查找 |
| `rmt-uia.exe` | Windows 控件树、状态查询、直接调用、读写文本、勾选和选择 |

独立使用时，每个涉及窗口的包都提供 `list_windows`，请从本包获取窗口编号。工作台会将这五个入口合并，在同一对话中复用编号。

### 下载和离线安装 OCR

在工作台运行「列出 OCR 语言」。如果已有目标语言，直接使用即可。文字识别、查找文字和组合搜索中的文字目标共用 Windows OCR，识别时无需联网。插件不会自动下载或安装系统组件。

**本机可以联网时**，打开 Windows 设置 → 时间和语言 → 语言和区域（Windows 10 为「语言」），添加所需语言或打开该语言的「语言选项」下载语言功能。无需更改显示语言。如果没有单独的 OCR 选项或仍无法识别，在管理员 Windows PowerShell 中按需安装。以下示例安装简体中文，安装美式英语时把 `zh-CN` 改为 `en-US`。

```powershell
$tag = 'zh-CN'
Add-WindowsCapability -Online -Name "Language.Basic~~~$tag~0.0.1.0" -ErrorAction Stop
Add-WindowsCapability -Online -Name "Language.OCR~~~$tag~0.0.1.0" -ErrorAction Stop
```

**本机不能联网时**，先在设置 → 系统 → 系统信息中查看 Windows 版本与系统类型。用另一台电脑从微软的 [Windows 11 语言和可选功能下载页](https://learn.microsoft.com/en-us/azure/virtual-desktop/windows-11-language-packs#prerequisites) 或 [Windows 10 FoD Disk 1 下载页](https://learn.microsoft.com/en-us/azure/virtual-desktop/language-packs#prerequisites) 选择匹配版本和架构的 ISO。若页面没有对应版本，请向系统管理员索取匹配的介质。

用 U 盘把 ISO 复制到离线电脑，双击装载。在管理员 Windows PowerShell 中将下方的 `D:\LanguagesAndOptionalFeatures` 替换为实际组件目录（Windows 10 通常为装载盘根目录），再执行以下命令。`-Online` 指当前运行的系统，`-LimitAccess` 限定使用本地来源。

```powershell
$source = 'D:\LanguagesAndOptionalFeatures'
$tag = 'zh-CN'
Add-WindowsCapability -Online -Name "Language.Basic~~~$tag~0.0.1.0" -Source $source -LimitAccess -ErrorAction Stop
Add-WindowsCapability -Online -Name "Language.OCR~~~$tag~0.0.1.0" -Source $source -LimitAccess -ErrorAction Stop
```

若系统提示需要重启，请先重启。再次运行「列出 OCR 语言」，确认出现目标语言后重试。简体中文可能显示为 `zh-Hans-CN`。微软提供了 [OCR 安装说明](https://learn.microsoft.com/zh-cn/windows/powertoys/text-extractor)和[离线组件来源说明](https://learn.microsoft.com/en-us/windows-hardware/manufacture/desktop/features-on-demand-v2--capabilities)。

### 可选插件

0.9.2 可从「插件 → 发现插件」安装，分发和签名步骤见[在线分发](../docs/在线分发.md)。官方可选插件和社区插件都需要先确认信任，工具授权独立管理。

[静态网页阅读](reader/README.md)、[浏览器自动化](browser/README.md)和[表格读写](spreadsheet/README.md)分别打包，按[外部插件方式安装和授权](../README.md#可选插件)，不计入预装清单。它们通过 MCP 提供工具，在清单中声明宏动作。两个网页插件都用 `instance: "isolated"` 隔离会话。

### 预装工具的宏用途

默认组合中，列出窗口、查看本地图片、执行 PowerShell 命令等对话工具没有声明为宏动作。MCP 插件提供具体操作和流程决策，宏服务解析变量、执行分支并响应停止，宏编辑器展示可用动作。宿主核对调用方、用途、当前工具定义和授权。实际可用的动作取决于当前启用的插件及其契约。

- [窗口管理](desktop/src/desktop/management.rs)的 `window_exists` 按完整标题 `title` 或标题片段 `titleContains`、窗口类 `class` 和进程文件名 `process` 的组合查找。至少填写一项，完整标题与标题片段互斥。检查包括最小化窗口，任意一个满足全部条件即返回 `exists=true`。操作具体窗口仍需唯一定位。位置和尺寸使用屏幕物理像素，指窗口外框。移动或调整大小前先还原，尺寸变化后重新枚举。`close_window` 只发送关闭请求，应用可能提示保存或拒绝。
- `clipboard_has_text` 仅检查文本格式。它与 `window_exists`、`file_info` 都可用于「等待条件」「条件循环」和条件监测。读取正文、操作窗口、修改文件需另行调用相应工具。文件不存在时 `exists=false`，路径受限或无权访问会报错。
- [文件管理](files/src/manage.rs)要求本机绝对路径，拒绝链接和受限路径。复制和移动只处理允许的数据类型，不覆盖，不改变文件扩展名，最多 4 层、256 项、合计 64 MiB。移动限同一卷。`recycle_path` 限 Windows 上的单个受支持文件（最多 64 MiB）或空目录。
- [运行程序](terminal/src/program.rs)的 `executable` 填本机 .exe 绝对路径，`arguments` 为最多 128 项的字符串数组，默认工作目录为程序所在目录。默认独立启动，返回进程 ID，停止宏不会关闭程序。设 `wait: true` 后可传最多 4096 字节的 UTF-8 标准输入，正常结束返回退出码和标准输出、错误输出（各最多 16 KiB）。停止、超时（20 秒）或主进程退出时，作业中剩余进程会被终止。
- `process_exists` 按完整文件名或 PID 检测，`list_processes` 返回最多 256 个匹配项。把目标的 `process_id` 交给 `close_process`，插件会核对 PID、创建时间和名称，只向同一登录会话中的唯一可见主窗口发送关闭请求。`requested=true` 后仍可用进程检测确认退出。
- `key_state` 接收一个 `key`，返回当前桌面的 `pressed`。短按可能在两次采样间结束。它和进程检测、组合搜索都支持条件监测，需先允许免确认读取。
- `export_screenshot` 选择 `window_id` 或 `desktop:true`。可用 `region` 指定相对客户区或虚拟桌面左上角的范围。`destination` 为 `file` 时在 `output_path` 指定本机已有目录下的新 PNG 绝对路径，为 `clipboard` 时替换整个剪贴板。结果不含图片。
- `http_request` 接收完整 `url`，支持 GET、POST、PUT、PATCH、DELETE、HEAD 和 OPTIONS。仅 POST、PUT、PATCH 可发送 `body`。请求头 `headers` 为字符串值对象，最多 32 项、合计 16 KiB。请求和响应正文各限 64 KiB UTF-8。默认超时 10 秒，最长 20 秒。不跟随重定向，不使用环境代理，不自动携带凭据。非 2xx 返回 `ok=false`、`status` 和 `body`。停止无法撤回已发送的请求。
- [交互插件](interaction/workbench.json)的两项动作默认需要授权。`request_input` 等待 1–300 秒，默认 180 秒。单选和多选提供 2–16 个不同选项，多选按选项顺序返回数组。取消或超时返回 `accepted=false`、`value=null` 和 `reason`（`cancel` 或 `timeout`）。`show_notification` 默认显示 3 秒，可用 `countdown` 显示倒计时，用 `wait` 等待通知结束。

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
- `bundled.json` 中的 `tools` 是随程序编译的预装工具策略。默认策略下，`auto` 只对已列明的本地只读工具生效。`argumentKiB` 和 `timeoutSeconds` 分别限制输入大小和调用时限。声明互操作数据请使用下文的 `toolMetadata`。结果展示、外发确认和记录摘要由消费工具的插件按各自契约处理。
- 工具返回标准 MCP 错误时，可在 `_meta` 中提供 `"local.rmt/errorCode": "timeout"`。预装工具可直接返回 `ToolError::Timeout`。宿主仅识别这一超时标记，不接受插件自行声明授权或取消状态。外部工具的错误正文仍然不会传给模型。
- 工具失败时可在 `_meta` 中提供 `"local.rmt/effect": "none"`（确定没有生效）、`"applied"`（已经生效）或 `"unknown"`（结果不明或部分生效）。Rust 工具可用 `ToolError::from(message).with_effect(Effect::Applied)`，也可组合超时和静态提示。只有确认未生效的写操作才能按宏的重试设置重放。缺省时只读调用按 `none` 处理，其他调用按 `unknown` 处理。无法识别的值按 `unknown` 处理。此字段不改变授权、停止或错误分类。

## 声明工具互操作数据

把以下示例合并到 `plugin.json` 的 `extensions["local.rmt.workbench"]` 中。原生工具包使用同目录的 `workbench.json` 存放这一段，制包时写入 `plugin.json`。保留原来的要求，在 `requires.capabilities` 中加入 `mcp.metadata.v1`，使不支持该协议的宿主拒绝启用。

`toolMetadata` 以命名空间区分不同插件约定，下一层键是 `mcp.json` 中的服务键、斜杠和工具原名。宿主把数据放入对应工具的 `metadata`，不解释其中的业务字段。宏服务读取 `local.rmt.actions.v1` 和 `local.rmt.flows.v1`。其他插件可以独立约定命名空间，例如 `org.example.stats.v1`。同一个工具可同时提供多份数据。

`toolAudiences` 使用相同的工具键。省略某项时沿用原有范围，列出通道只能收窄范围，空数组关闭全部通道。`interactive`、`automation`、`recording`、`monitor` 和 `view` 分别对应交互、自动化、录制、监测和手动视图。可见性不授予调用权。监测仍只允许当前绑定的工具及经过核对的辅助工具，视图仍只能调用本插件的普通外部工具。旧清单仅按[冻结规则](../migrations/tool-metadata.json)导入，迁移时应明确保留这些限制，同一工具不要重复声明新旧格式。

## 扩展定位点击

本地 MCP 插件可以提供定位算法。给工具声明 `readOnlyHint: true`、`destructiveHint: false`、`openWorldHint: false`。

```json
{
  "requires": {"capabilities": ["mcp.metadata.v1"]},
  "toolMetadata": {
    "local.rmt.actions.v1": {
      "worker/locate": {"macro": true, "locator": {"space": "screen"}}
    }
  }
}
```

`screen` 返回物理屏幕坐标，支持负数。`client` 返回窗口客户区坐标。编辑器按当前范围列出兼容工具，并从工具的输入定义生成表单。插件只收到用户填写的参数，不会自动收到窗口句柄、截图或其他定位方式的结果。需要特定目标信息时请声明相应参数。

命中时返回 MCP `structuredContent`，例如 `{"found":true,"center_x":320,"center_y":180}`，坐标必须为整数。明确未命中返回 `{"found":false}`。多处命中无法区分时应报告错误。查找可能重复执行，插件应只读取信息，宏服务另行请求点击工具。只使用可信插件，工具注解由插件作者声明。

## 扩展定位修复

本地只读 MCP 工具可以为失败的点击提供修复建议。沿用上节的能力要求和只读、本地工具注解，在 `toolMetadata["local.rmt.actions.v1"]` 中加入以下条目。

```json
{
  "worker/review": {"macro": true, "repair": {"mode": "suggest"}}
}
```

输入定义中声明对象参数 `context`。用户选择插件并确认分析时，工具收到失败信息、定位范围、定位方式和用户选择读取的控件候选。截图、完整宏和控件选择器不会附带发送。

```json
{"context":{"error":"未找到控件","scope":"window","methods":[{"type":"control","label":"控件 · 提交"}],"candidates":[{"id":"C1","title":"Button · 确认提交"}]}}
```

通过 MCP `structuredContent` 返回说明和建议。每条建议使用候选中的原始 `id` 或一行 OCR 查找文字 `text`，二选一。没有合适建议时返回空数组。宏插件在本地解析候选，用户可以先测试定位，再决定是否应用。

```json
{"summary":"按钮名称可能已变化","suggestions":[{"id":"C1","reason":"控件名称与原操作相符"},{"text":"确认提交","reason":"可以尝试按文字定位"}]}
```

## 扩展宏触发器

插件可以把一个本机只读工具声明为事件来源。宏编辑器生成设置表单，宏服务按每条规则的间隔请求工具，负责暂停、恢复和启动宏。宿主逐次核对权限。提供工具的插件判断哪些变化算作新事件。

```json
{
  "requires": {"capabilities": ["mcp.metadata.v1"]},
  "toolAudiences": {"local/file_updated": ["automation", "recording", "monitor"]},
  "toolMetadata": {
    "local.rmt.actions.v1": {
      "local/file_updated": {
        "macro": true,
        "trigger": {"mode":"event","interval":1000}
      }
    }
  }
}
```

- MCP 工具设置 `readOnlyHint: true`、`destructiveHint: false`、`openWorldHint: false`。只信任来源可靠的插件，这些注解由插件自报。需要每次询问时，后台检测会停止并提示检查授权。
- 输入结构声明字符串 `cursor`，其余参数由用户填写固定值。宏服务首次传空字符串，以后传上次返回的游标。间隔为 500–60000 毫秒，省略时默认 500 毫秒。游标不会写入宏库。
- 返回 `structuredContent`，例如 `{"cursor":"rev-27","fired":true}`。游标为 1–4096 字节的 UTF-8 字符串。请为每个新事件提供不同于上次的游标，或用新游标配合 `false` 跳过一次变化。只有游标改变且 `fired` 为真才会触发，单次采样至多启动一次。首次采样、连接或授权改变、暂停恢复及错误恢复只记录当前位置。宏忙碌期间不积压事件。宏结束后，宏服务会丢弃同一宏尚未完成的事件采样，尽快用空游标重新取得当前位置。重新采样前的变化计入基线，就绪后才会接收新事件。
- 宏编辑器只将该工具列为触发来源。示例保留 `monitor` 供采样，排除了交互和手动视图。事件不携带可执行步骤或运行参数，宏仍使用用户在触发器里配置的参数。

**本机试用**　安装 Node.js 后，将[文件事件示例](examples/file-events)整个目录复制到 `<home>/plugins/file-events`，刷新插件列表并信任启用。在「宏 → 触发器 → 插件事件」中填写本机测试文件的绝对路径并保存。新建或修改文件可触发宏，删除只更新游标。示例仅检查文件状态，两次检测之间的多次写入可能合并。示例默认不安装。

## 宏包和动作包中的继承

默认只保留步骤的已保存参数。显式选择跟随导入环境时，版本 1 的包增加可选 `followDefaults: true`，工具步骤的 `inheritFields` 仅列出已选择继承的字段。导入按提供方、服务名、动作名和已保存定义核对，显示目标环境的参数变化。缺少可核验定义时保留原值，执行前仍须核对。旧读取器可使用随包保存值。包内预设编号在各自目标宏内唯一，重新分配宏编号时保留预设编号，调用与触发器的 `linkedPresetId` 按目标宏解析。导入不启用触发器。

## 宏录制回执

通过宏服务的可选方法 `record` 调用。先读 `op: "options"`，仅在返回 `draftReceipt: true` 时启用回执。为每次录制独立生成随机的 `id` 和 `receipt`（例如两个 UUID，回执须为 16 至 128 个英文字母、数字、连字符或下划线）。在 `start`、`draft` 和 `discard` 中使用同一对值。录制请求必须来自原页面与接收通道，服务只认宿主外层帧的 `callerScope`。不得放进日志、宏步骤或导出内容。未启用时仍按原约定一次读取。

结束后等 `status.done` 为真再读取 `draft`。结果不明时按原标识重取，切勿再次启动采集。服务在首次生成草稿后最多暂存 60 秒，重取不延长。预览接收完成后用 `discard` 清除服务内的副本。新采集成功启动、服务重新加载或退出也会清除。未生成草稿的会话仍须维持心跳。重取不提供跨重启恢复。

返回的键鼠事件可附带 `event`，含原始动作名 `name`、参数 `args`、空间 `space`（`desktop` 或 `window`）以及窗口空间的选择条件 `window`。事件不具备执行资格。只有经用户选定的 `variants` 候选才能成为待写入步骤，回放仍需重新核对定义和权限。

## 扩展宏录制

Windows 录制器支持动作映射、事件源和整理建议，可单独使用。下面是 `toolMetadata["local.rmt.actions.v1"]` 的内容，`worker` 对应本插件的 MCP 服务名。请保留 `mcp.metadata.v1` 能力要求。如需限制范围，录制期间调用的工具须允许 `recording`，实际回放的动作须允许 `automation`。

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

**动作映射**。窗口标题等于「订单」，录制器识别到 `invoke_control`，且其参数与非空 `match` 中的每个字段完全相符时，预览可改选插件的 `save` 动作，参数为 `{"id":"A"}`。也可匹配 `click_window`、`drag_mouse`、`scroll_mouse`、`press_key` 或 `key_chord`。匹配由宏插件在本机完成，动作提供者收不到录制内容。匹配不要求原键鼠回放工具可用。仅有插件转换候选时默认不勾选，事件源只保留已核验动作的来源、名称与参数，不将轮询游标或额外字段写入事件。

**插件事件源**。只使用可信的本机插件。为 `observe` 声明字符串入参 `cursor`，工具注解设为 `readOnlyHint: true`、`destructiveHint: false` 和 `openWorldHint: false`。这些是插件声明，工作台无法保证外部程序的实际行为。用户勾选后，窗口模式仅在目标窗口处于前台时轮询，整个桌面模式无需窗口。间隔默认为 500 毫秒，范围为 200 至 60000 毫秒。每次只传该来源自己的游标。

首次调用或恢复录制、重新获得焦点后，收到 `{"cursor":""}` 时应返回当前游标作为起点，此次事件会被忽略。后续调用可通过 MCP 的 `structuredContent` 返回以下内容。

```json
{"cursor":"42","events":[{"action":"save","args":{"id":"A"}}]}
```

游标应为非空字符串，最多 512 字节。游标不变时忽略事件，每批最多 64 条。动作须来自同一插件、同一服务并声明 `macro: true`，不能引用来源工具自身。仅接收符合动作参数定义的字面量对象，最多 8192 字节，不能包含宏变量绑定。事件默认未勾选，用户可核对后插入，运行时仍需照常授权。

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

摘要最多 300 字，理由最多 120 字，均须非空。按推荐顺序列出候选编号。无合适项时返回空数组。重复或未知编号、额外字段都会导致整份回复被拒绝。步骤和参数由宏插件根据本地录制生成。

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

点击「工具」右侧箭头，选择「刷新列表」，展开「插件」。核对来源、路径和内容后点击「信任并启用」。此选择保存在 `<home>\plugins.enabled.json`。工作台按安装路径、清单、文件内容和回执核对安装指纹。**插件进程以当前用户权限运行，工作台不提供进程沙箱。** 关闭对话工具不会阻止服务启动。更新前请先停用插件，修改插件文件后刷新并重新核对来源。

提供给模型的工具由 AI 插件选择。在「安全与权限」按调用包、安装指纹、用途和目标工具配置[调用授权](../docs/工具授权与迁移.md)。外部服务的 `tools/list` 可提供 MCP `annotations`。自动判断模式下，免确认的外部工具须声明 `readOnlyHint: true` 且 `openWorldHint: false`。仅写入询问模式要求明确只读。若同时声明 `destructiveHint: true`，两种模式都会询问。更换调用插件、安装修订或工具定义后需要重新核对授权。

在聊天工作区键入 `/` 并点选候选技能，可按顺序手选多份。也可单独勾选允许模型按需读取的技能。两种方式均须在本次请求中确认接收方与使用范围，工具调用另行核权。技能提供方只需贡献资料。依赖、引用资料以及消费方授权见[技能交付协议](../docs/服务插件SDK.md#按请求交付技能)。

## 工作台版本与能力

工作台 0.5.0 起支持以下可选声明。顶层 `version` 是插件自己的版本，`extensions["local.rmt.workbench"].requires` 约束运行环境。只依赖某项能力时只写 `capabilities`，不必跟随工作台每次发版。

```json
{
  "$schema": "https://agent-plugins.org/schemas/1.1.0/plugin.schema.json",
  "name": "local-report",
  "version": "1.3.0",
  "extensions": {
    "local.rmt.workbench": {
      "requires": {
        "host": ">=1.0.0, <2.0.0",
        "capabilities": ["mcp.tools", "plugin.instances"]
      }
    }
  }
}
```

- `host` 和 `capabilities` 均可省略，同时声明时需要全部满足。`host` 使用 Cargo 的 SemVer 范围语法，建议写明确的比较符，精确版本写 `=0.5.0`。能力名区分大小写。
- 可选的 `runtime` 说明插件的 MCP 服务需要的本机运行环境。浏览器插件的示例是 `"requires": {"runtime":{"node":">=22"}}`。目前仅支持 Node.js，值为不超过 128 个字节的 Cargo SemVer 范围。见 [requires 的 JSON Schema](requires.schema.json) 和 [完整插件示例](browser/plugin.json)。保留 Agent Plugins 标准的顶层 `$schema`。旧版工作台可能拒绝新增要求字段。
- 在 `mcp.json` 中使用 `"command":"node"`。工作台仅从自身 PATH 的绝对目录解析 Node.js，忽略插件的 PATH 和工作目录。Windows 读取程序文件版本，Unix 在信任启用后才用宿主固定的 `node --version` 检测。声明不能指定探测命令、路径或参数。
- 运行环境缺失、版本不符或无法确认版本时，用户仍可安装、信任和启用插件，MCP 服务暂停启动，技能保持原有启用规则。依赖就绪后在「更新」的插件行点击「重新检测」，工作台刷新插件目录和已启用的服务，仍按原有信任和授权规则处理。若修改了系统 PATH，请完全退出工作台并重启以加载新环境。独立实例通过服务发现后显示「服务已就绪，按需启动」，不表示已经打开浏览器窗口。
- 省略 `requires` 保持原加载方式。未知必需能力、未知要求字段、错误类型或版本不满足时，插件留在列表中，宿主会阻止服务启动和技能使用。原信任记录不被覆盖。满足要求后仍执行原有的来源和授权检查。
- MCP 进程可读取宿主注入的 `RMT_WORKBENCH_HOST`，其中包含宿主版本、能力和平台。旧工作台和其他 MCP 客户端可能没有该变量，也可能忽略 `requires`。依赖新宿主才能安全执行的服务应在自身启动时复查。
- 原生 `runtimeService` 如需配置输入，应声明 `services.inputs.v1` 能力、`service.inputs` 权限和 `runtimeService.inputs` 槽名。用户为[当前安装显式绑定输入](../docs/服务插件SDK.md#为一次安装指定输入)。槽名不能用来索取任意环境变量，旧变量、旧授权和其他安装的绑定不会自动生效。
- 工作台对外部工具的单次调用参数总量限制为 16 KiB，按 UTF-8 JSON 计算。工具列表中的 `argumentKiB` 由宿主提供，编辑器用它提前提示。宿主在派发前核对最终参数对象，包括流程的 `_flow`、录制整理和定位修复的 `context`。插件可设置更小的业务限额，不能通过清单放宽宿主限制。

| 能力 | 含义 |
| --- | --- |
| `mcp.tools`、`skills` | 本地 MCP 工具、技能资料包 |
| `skills.access.v1` | 按工作区、服务方法和当前选择列目录、请求并核准交付技能 |
| `mcp.metadata.v1` | 按命名空间传递工具元数据，按 `toolAudiences` 限制可用通道 |
| `tools.callerPolicy.v1` | 按调用包、修订、用途与目标核对工具授权 |
| `mcp.errorEffect` | 识别工具失败后的生效状态，限制自动重试 |
| `plugin.instances`、`session.preview` | 服务实例策略、独立会话本地预览 |
| `ui.editors`、`ui.contributions` | 0.6.0 起支持插件声明参数编辑器和动作表单 |
| `ui.packages`、`plugin.packages` | 0.6.0 起支持本地界面与插件安装包 |
| `ui.pages`、`ui.sidebars`、`ui.panels` | 0.7.0 起支持独立页面、右侧栏和弹出面板 |
| `ui.toolActions` | 0.7.0 起支持用户在视图中手动调用本插件的普通外部 MCP 工具 |

能力表示宿主理解相应协议，不保证某个具体插件已安装、启用或获准运行。旧版宏工具的动作、流程、触发、录制、定位和定义等[元数据名称](../migrations/metadata-requirements.json)仅在读取旧要求时识别。宿主不再公布这些名称。新界面插件依赖具体服务时请使用 `requiresServices` 和 `requiredOperations`，可选服务用 `uses`。实际功能和授权以运行时服务发现结果为准。

### 工具定义与已有宏

宿主按当前工具定义生成完整指纹 `definition`，覆盖原始风险声明、元数据和调用范围。宿主用它核对授权及运行中变更。宏服务从这份目录提取动作和流程，经可选的 `catalog` 方法向宏编辑器提供绑定信息。编辑器按完整指纹关联结果。旧版指纹无法区分普通写入和破坏性写入，宏服务只为本机只读工具及已核实风险的内置历史绑定提供 `legacyDefinition`。

新宏步骤的 `definition` 保存宏服务计算的 `macroDefinition`，带 `v2:` 前缀。标题、说明及参数和输出字段的展示文字可以变化，工具身份、输入输出结构、默认值、风险和流程定义仍参与校验。外部动作的检测条件、触发模式、定位坐标系和刷新窗口要求也参与校验。旧步骤缺少这些依据时，即使工具只读，也需要重新核对。宏服务认可的历史等价关系只用于匹配步骤，不能恢复授权。

[更新前的批量迁移](../README.md#升级插件与迁移已有宏)只处理定义一致或宏服务已核实的历史绑定，保留历史参数限制。无旧指纹或有破坏性变化时需要逐处检查。发布不兼容的新动作时，可以保留旧工具名和旧接口，用新工具名提供新行为，方便用户分批升级。相同接口背后的业务行为变化无法仅靠指纹识别。

### 参数编辑器和界面贡献

把以下内容放在 `plugin.json` 的 `extensions` → `local.rmt.workbench` 内。工具本身仍由 MCP 提供，示例要求 `size` 是有上下限的整数，`color` 是字符串。完整可运行示例见 [file-events](examples/file-events/plugin.json)。

```json
{
  "requires": {"capabilities": ["mcp.metadata.v1", "ui.editors", "ui.contributions"]},
  "editors": {
    "fontSize": {"type": "slider", "step": 1},
    "ink": {"type": "color"}
  },
  "views": {
    "label": {
      "description": "设置标签样式",
      "groups": [{"title": "外观", "fields": ["size", "color"]}],
      "presets": [{"title": "醒目", "values": {"size": 24, "color": "#c85036"}}]
    }
  },
  "toolAudiences": {"local/file_label": ["automation", "recording", "monitor"]},
  "toolMetadata": {
    "local.rmt.actions.v1": {
      "local/file_label": {
        "macro": true, "view": "label",
        "editors": {"size": "fontSize", "color": "ink"}
      }
    }
  }
}
```

- `"view": "label"` 引用的是宏动作表单。示例没有开放 `view` 手动调用通道。每个插件只引用自己清单内的编辑器与视图。启用且兼容时生效，停用或刷新后随目录一起重建。声明不能向主界面插入脚本、HTML、样式或任意按钮回调。
- 不提供宏动作的插件也可贡献界面。比如在 `views` 中加入 `"setup": {"target":"plugin.details","title":"开始使用","steps":["选择数据目录","打开工具列表"]}`。目标 `plugin.details` 对应插件详情，`plugin.sidebar` 对应插件侧栏。每处最多展示 4 项，每项可写 `title`、`description` 和最多 8 步纯文本说明。省略 `target` 或写 `macro.form` 的视图仅用于动作表单。
- 字符串支持 `text`、`multiline`、`path`、`color`，可写 `placeholder`。数字滑块 `slider` 读取参数的 `minimum`、`maximum`，`step` 默认 1。枚举用 `select`，`labels` 按 `enum` 顺序逐项对应。编辑器与参数类型不匹配时使用默认输入框。请避开内置名称 `bindings`、`image-picker`、`window-picker`、`rows`、`multiline`。
- 每个视图最多显示 32 个分组和 16 个预设。未分组字段仍会显示。预设可一次填入至多 32 个符合约束的简单值，不能覆盖变量绑定或未完成的输入。应用预设只修改参数，支持一次撤销，不运行工具。展示变化不改变宏的执行约束或授权规则。

### 独立页面、侧栏和面板

在 `extensions` → `local.rmt.workbench` 声明所需能力和 `views`。下面的示例使用 [离线文本工具](examples/text-utils/plugin.json) 的 `local` 服务。插件可单独发布，无需注册宏动作，也无需为特定插件修改工作台。用到哪种视图就声明相应的能力，使用工具块时再声明 `ui.toolActions`。

```json
{
  "requires": {"capabilities": ["ui.pages", "ui.sidebars", "ui.panels", "ui.toolActions"]},
  "views": {
    "overview": {
      "target": "workbench.page",
      "title": "文本统计",
      "blocks": [
        {"type": "tool", "tool": "local/text_stats"},
        {"type": "open", "view": "clean", "title": "整理重复行"}
      ]
    },
    "quick": {
      "target": "workbench.sidebar",
      "title": "文本工具",
      "blocks": [
        {"type": "text", "text": "请粘贴要处理的文本。"},
        {"type": "open", "view": "overview"}
      ]
    },
    "clean": {
      "target": "workbench.panel",
      "title": "整理重复行",
      "blocks": [{"type": "tool", "tool": "local/duplicate_lines"}]
    }
  }
}
```

- 视图 ID 以英文字母开头，只含英文字母、数字、下划线或短横线，最多 64 个字符。保留 `constructor` 和 `prototype`。同名视图在不同插件中独立。标题必填，最多 60 个 UTF-16 代码单元。可选的 `description` 最多 500 个。每个插件最多展示 24 个工作台视图，每个视图读取前 32 个块。
- `text` 展示最多 2000 个代码单元的纯文本。`open` 只跳转到本插件的视图。`tool` 通过 `服务名/工具原名` 选择本插件的普通外部 MCP 工具。工作台使用工具输入结构生成表单，支持文本、数字、枚举、布尔值和 JSON。结构化对象、表格和文本结果由工作台显示。表格最多预览 12 列和 100 行，超出时可查看 JSON。
- 插件声明不能插入 HTML、脚本、外部网页、样式、隐藏参数或自定义回调。工具块只能调用本插件允许 `view` 的普通外部 MCP 工具，不能使用其他插件、预装特权工具或技能。流程、事件源和仅用于自动化的工具应在 `toolAudiences` 中明确排除 `view`。宿主不会从业务元数据推断用途。全局禁止规则仍生效，视图不会继承交互和自动化的免确认授权，也不会获得工作台的数据或会话句柄。
- 用户点击运行后，宿主根据已启用的清单和当前工具目录生成单次请求，固定插件版本标识、工具定义和参数。是否需要确认由当前视图策略和工具风险决定。请求有效期 3 分钟，每个窗口最多保留 4 个待确认或执行中的请求。提交时复核服务和权限。调用沿用 MCP 实例策略和并发限制，输入按序列化后的 JSON 计算，普通外部工具上限 16 KiB，返回值上限 256 KiB。插件进程仍按当前用户权限运行，只启用可信插件。
- 视图随插件停用、替换或页面重载清理。工作台不会把视图操作写进对话、宏或模型上下文。独立功能应把持久状态放在插件自己的 `PLUGIN_DATA`。界面表现由官方前端包实现，增加宿主调用类型或改变授权规则仍需升级本体。

Windows 可执行 `npm run test:views:e2e`。测试会将示例打成临时 ZIP，在独立数据目录验证安装、切换、权限变化和退出清理。

### 独立更新包的制作与签名

社区 ZIP 根目录直接放 `plugin.json` 和服务、技能等文件，清单填写非空 `version`，推荐使用 SemVer。支持存储和 Deflate 压缩，包上限 128 MiB，展开后上限 256 MiB、4096 项、32 层，不支持链接或加密包。插件持久数据放在 `PLUGIN_DATA`。打包和安装均不执行插件业务。[内置 MCP 工具](bundled.json)的保留名称只能通过签名包更新。随包工作区和业务服务仍按普通插件安装、停用或卸载。安装器不会给新版本自动授予旧版的免确认权限。

工作台与普通界面插件共用 ZIP、根目录 `plugin.json` 和 `.rmtplugin` 签名格式。工作台通过 `extensions["local.rmt.workbench"].workbench` 声明 `api: 3`、入口 `index.html` 和所有相对路径脚本与样式。单个工作台包上限 16 MiB。同一工作台升级时递增插件版本，宿主版本须落在 `requires.host` 范围。替代工作台与默认工作台具有相同的宿主访问能力，必须经过发布方签名。无公钥时只接受与当前宿主记录逐文件相符的默认工作台 ZIP。旧版签名 `.rmtui` 仅供兼容读取。

入口和基础交互初始化成功后调用 `updates.handshake`，传入 `{"api":3,"requires":["tools.catalog","sdk.workbench.v1","tasks.v1","tools.sourcePolicy","tools.callerPolicy.v1"]}`。其中 `sdk.workbench.v1` 和 `tools.sourcePolicy` 为必需声明。管理调用方授权还需 `tools.callerPolicy.v1`，参见[工具授权与迁移](../docs/工具授权与迁移.md)。不要等待对话等业务数据加载成功。宿主在 30 秒内未收到有效确认会按启动失败处理。

发布方使用自己保管的 Ed25519 PEM 私钥离线签名。私钥应存放在仓库和所有打包目录外。下列 Windows x64 示例中，`$key` 为私钥路径，`$zip` 为已构建的单个预装插件 ZIP 路径。工作台独立归档直接使用同次整包构建的副本。

```powershell
$env:RMT_RELEASE_PUBLIC_KEY = node tools/sign-release.mjs public $key
npm run package:windows
$uiVersion = (Get-Content -Raw -LiteralPath packs/workbench/plugin.json | ConvertFrom-Json).version
node tools/sign-release.mjs plugin "dist/plugins/rmt-workbench-ui-$uiVersion-windows-x64.zip" $key "dist/workbench-$uiVersion.rmtplugin"
node tools/sign-release.mjs plugin $zip $key dist/basic.rmtplugin
```

建议编译宿主时用 `RMT_RELEASE_PUBLIC_KEY` 固定公钥。仅在构建时未固定公钥的情况下，也可由维护者将 `public` 命令输出的单行 Base64 公钥以 ASCII 保存到可信程序目录中的 `rmt-release.pub`，再重启。不要从更新包中获取公钥，也不要在工作台数据目录中部署公钥。签名工具拒绝覆盖已有输出。Windows 开发构建可运行 `npm run test:updates:e2e`，测试使用临时密钥、程序副本和独立数据目录。

## 插件自定义日志

本地 MCP 服务可以在初始化响应的 `capabilities` 中声明 `"logging": {}`，然后通过标准输出发送单行 JSON-RPC 通知。通知使用 `notifications/message`，省略 `id`，无需等待回复。例如，记录一次批处理进度。

```json
{"jsonrpc":"2.0","method":"notifications/message","params":{"level":"info","logger":"batch","data":{"message":"已完成本批转换","count":8,"elapsedMs":120}}}
```

在工作台日志中选择「插件」查看。级别 `debug`、`info`、`warning`、`error` 分别对应调试、信息、警告、错误，`notice` 归入信息，`critical`、`alert` 和 `emergency` 归入错误。实际记录受工作台日志级别设置限制。

- `logger` 可省略，最多保留 64 个字符。`data` 可用一段文字或包含 `message` 的对象，正文最多保留 320 个字符。对象还可附带数值字段 `count`、`total`、`attempt`、`elapsedMs`、`durationMs`，其余字段会被忽略。
- 工作台从当前连接确定插件名、服务名和进程号。连接上只有一次工具调用在执行时，日志可自动关联该调用的追踪标识。宿主取消等待后，已经发出的请求仍计入并发，直到收到响应或断开连接。并发调用无法区分时不做关联。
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

可选的 `sessionPreview: true` 仅用于 `isolated` 服务。用户点击「查看当前画面」时，工作台向当前已授权实例发送 MCP `resources/read`，固定读取 `rmt://session/preview`。服务需要声明 `resources` 能力，并在约 3 秒内返回同一 URI 的单个 `image/png` 资源，尺寸不超过 1920 × 1080，解码后不超过 4 MiB。服务需允许预览和正在执行的工具并行，读取不得触发其他操作。预览无模型工具入口，工作台不把画面写入聊天记录或日志。

插件使用 `notifications/message` 写入工作台日志，避免包含参数、凭据或网页原文。若要在操作失败时展示明确的本地提示，在 `extensions["local.rmt.workbench"].errorHints` 声明键及单行文案，在工具错误结果的 `_meta["local.rmt/errorHint"]` 返回对应键。未声明的键只会显示通用错误。提示不发送给模型。

工作台启用插件和手动刷新时，会短暂启动独立服务来读取工具列表，随后关闭。服务启动时不要直接执行有副作用的业务。真正运行时，工作台再次校验工具定义。独立进程意外退出后，本次运行不会用一个空白进程继续。条件监测中，每条规则复用自己的独立进程，暂停、停用或检测失败时释放，恢复后重新建立基线。独占服务只在单次采样期间占用。

取消排队的请求不会调用工具。独占服务在调用中途被取消或超时后，工作台会关闭该连接，下次调用重新启动服务。共享和独立服务收到取消通知后应及时停止对应操作。设置了并发上限时，工作台在收到该请求的结果或错误前会保留其名额。若 2 秒后仍未收到回复，工作台会等待其他正在执行的调用结束，再关闭未响应的连接。共享服务可在下次调用前重连。独立实例不会自动重建已丢失的会话。取消无法撤销已经执行的外部操作。

每次启动进程时，工作台通过环境变量提供唯一标识 `PLUGIN_INSTANCE_ID` 和临时目录 `PLUGIN_INSTANCE_DATA`，目录位于 `<home>/runtime/<实例标识>`，关闭服务时清理。将浏览器用户配置目录等临时状态放在这里。原有的 `PLUGIN_DATA` 仍由同一插件的所有实例共享，适合保存持久设置。进程隔离不限制插件对系统文件的访问。

未声明策略的服务沿用共享模式。配置无效的服务会停用并在插件详情中提示，其他有效服务仍可使用。修改清单后需刷新并重新信任社区插件。

## 声明宏动作

同一动作的独立实现可分别在 `toolMetadata["local.rmt.actions.v1"]` 的对应工具上声明 `"macro":true` 和 `"actionContract":{"publisher":"fixture.local","id":"text/echo","major":1}`。示例约定接收字符串 `text`，按原文返回文本，不产生业务写入。发布者与标识为非空字符串，主版本为正安全整数。三个字段完全相同才列为直接替换候选。工具名和服务名可以不同。声明一致不保证行为一致，也不转移原工具授权。确认仅替换该步骤，保留独立参数，重新核实目标工具。

要让宏插件识别某个工具，在 `plugin.json` 中加入以下声明。示例使用 `mcp.json` 中的服务键 `translate` 和该服务返回的工具原名 `translate_text`。工具仍须通过 MCP `tools/list` 提供实际定义。

```json
{
  "extensions": {
    "local.rmt.workbench": {
      "requires": {"capabilities": ["mcp.metadata.v1"]},
      "toolMetadata": {
        "local.rmt.actions.v1": {
          "translate/translate_text": {
            "macro": true,
            "category": "翻译",
            "fieldOrder": ["text", "language"]
          }
        }
      }
    }
  }
}
```

`"macro": true` 是 `local.rmt.actions.v1` 中约定的动作标记，由宏服务和编辑器解释。分类、图标、`fieldOrder` 和 `editors` 均可省略。列出的输入字段按指定顺序排列，其余字段仍会显示。元数据不作为调用参数发给 MCP 工具。宏动作库的可见性不改变对话中的选择或已有宏的绑定。修改后刷新插件列表，核对内容并重新信任。

启动程序、调整窗口大小等操作可能让缓存的窗口编号失效。可在工具声明中设置 `"refreshWindows": true`，使后续按窗口条件定位的步骤重新获取窗口列表。此声明不会主动枚举窗口、自动重试动作或绕过授权。下一次定位仍要求匹配结果唯一。

如果该动作只供自动化运行，在 `toolMetadata` 同层加入 `"toolAudiences": {"translate/translate_text": ["automation"]}`。若原工具还用于录制和监测，应保留 `["automation", "recording", "monitor"]`，排除交互和手动视图。此范围不限定具体调用插件，也不授予执行权限。其他 MCP 客户端有自己的发现与授权规则。

### 多行输入与条件字段

在工具声明中可用 `editors` 为字符串指定多行输入框，用 `fieldWhen` 按另一个枚举字段的值显示可选参数。例如[数据处理插件](data/workbench.json)的「文本提取」仅在正则模式下要求填写表达式。

```json
{
  "editors": {"text": "multiline"},
  "fieldWhen": {"pattern": {"field": "mode", "values": ["正则"], "required": true}}
}
```

选择字段未填写时按其默认值判断。切换模式只隐藏没有值和草稿的无关字段，已有内容会保留并提示清空或切回。选择字段绑定变量时，表单保留各选项，插件须在调用时校验参数。条件必填字段应在 `inputSchema` 中声明为可选，表单提示不会取消原有必填要求。

### 分项编辑数组

[组合搜索](vision/workbench.json)设置 `"editors":{"targets":"rows"}`。在工具的输入结构中将 `targets` 声明为数组，用 `items.oneOf` 列出对象类型。每种对象的 `properties.type.const` 使用唯一非空字符串，例如 `image`、`color` 或 `text`。编辑器据此显示各类型的参数表单。也可展开「编辑 JSON」直接修改数组，插件仍需自行校验。

### 在对象中插入变量绑定

可为对象字段声明 `"editors":{"variables":"bindings"}`。例如[变量计算](basic/workbench.json)的表达式为 `单价 * 数量`，宏参数可写成 `{"variables":{"单价":{"$var":"宏.价格"},"数量":2},"expression":"单价 * 数量"}`。宏服务先解析路径，插件只收到表达式和显式传入的值。独立 MCP 客户端直接传数字。

### 声明条件监测

适合反复调用的只读工具可同时声明监测用途。在 `requires.capabilities` 中加入 `mcp.metadata.v1`，把下面的条目放在 `toolMetadata["local.rmt.actions.v1"]` 中。若配置 `toolAudiences`，应保留 `monitor` 供后台监测，宏运行中检测还需 `automation`。MCP 工具需声明只读，成功时返回含有对应字段的结构化结果。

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

在 `plugin.json` 的 `toolMetadata` 中使用 `local.rmt.flows.v1` 命名空间。键为 `mcp.json` 中的服务键和工具原名。标题、说明和参数来自 MCP 工具定义。宏服务校验分支和 `_flow`，编辑器将有效流程放入「流程控制」。与[次数循环](basic/workbench.json)一样，示例将调用范围限制为自动化和录制，排除交互、监测和手动视图。

```json
{
  "extensions": {
    "local.rmt.workbench": {
      "requires": {"capabilities": ["mcp.metadata.v1"]},
      "toolAudiences": {"basic/repeat_count": ["automation", "recording"]},
      "toolMetadata": {
        "local.rmt.flows.v1": {
          "basic/repeat_count": {
            "icon": "branch",
            "loop": true,
            "branches": { "body": "重复执行" }
          }
        }
      }
    }
  }
}
```

分支名使用 1 至 64 个字母、数字、下划线或短横线。每个分支都可以放入其他插件的动作、条件或流程。更新声明后，原有宏保留参数和分支，用户需核对变化后才能继续使用。

工具的 `inputSchema.properties` 中须声明 `"_flow": {"type":"object"}`。宏编辑器隐藏这个参数，由宏服务在执行时填写，其余参数沿用普通工具表单。首次请求示例如下。

```json
{"count":3,"_flow":{"state":null,"previous":null,"result":null}}
```

每次调用在 MCP 的 `structuredContent` 中返回一条指令。

| 返回示例 | 宏服务行为 |
| --- | --- |
| `{"op":"run","branch":"body","state":1,"value":1}` | 将 `value` 绑定到用户设置的本轮变量，执行指定分支，完成后再次调用流程工具。 |
| `{"op":"wait","milliseconds":500,"state":1}` | 等待正整数毫秒后再次调用。停止宏会中断等待。 |
| `{"op":"check"}` | 仅供声明了 `probe: true` 的流程使用，执行用户选定的只读检测动作。 |
| `{"op":"done","value":3}` | 结束当前流程，将 `value` 保存到用户指定的结果变量，继续下一步。 |
| `{"op":"error","message":"输入数据有误"}` | 报告可捕获的流程错误。消息文字即使为「已取消」也不会触发宿主停止。未捕获的错误会终止宏。 |

下一次请求的 `state` 来自上次返回值。执行分支后，`previous` 为分支名，`result` 仅包含用户在「变量与回传」中为该分支指定的值。未指定时为 `null`。等待后两者均为 `null`。每轮分支有自己的局部变量。流程工具不会收到完整宏、窗口授权或其他变量表。若要传递工具输出，建议只选必需的字段。

可在流程声明中加入 `"loop": true`，让该流程支持「继续循环」和「跳出循环」。省略时，分支里的循环跳转交由最近一层声明了 `loop` 的外层循环处理。两种跳转都跳过本轮剩余动作及分支回传。

- 「继续循环」会再次调用普通循环工具，保留上次的 `state`，`previous` 为刚才的分支名，`result` 为 `null`。逐项遍历直接进入下一项。
- 「跳出循环」会直接离开该循环，结果为 `null`，宏服务不再调用该次循环的控制器。
- 「结束宏」在任何分支都能直接结束本次运行。宏服务将返回值交给调用方，流程工具不会收到该值。

工作台会在每次调用前检查插件和工具授权。允许一次只覆盖这次决策，选择「本次运行允许此工具」可覆盖同一宏接下来的决策。每个子动作仍单独检查授权。控制器可按[服务实例与并发](#服务实例与并发)配置隔离模式。

可参考[基础插件的次数循环](basic/src/main.rs)和[外部双分支测试插件](../conformance/fixtures/flows.mjs)，新清单参照[流程声明](basic/workbench.json)。

### 逐项遍历

在 `toolMetadata["local.rmt.flows.v1"]` 的流程条目中声明 `each: true` 时，还须设置 `loop: true`，不能启用 `probe` 或配置分支回传。例如[遍历数组](data/workbench.json)的声明如下，调用范围与上例相同。

```json
{"data/for_each":{"branches":{"body":"循环体"},"loop":true,"each":true}}
```

工具接收普通流程的首次 `_flow` 参数，在 `structuredContent` 中返回 `{"op":"each","branch":"body","items":["甲","乙"]}`，失败时可返回 `error`。分支必须已声明，`items` 必须是最多 4096 项的数组。只有声明了 `each` 的流程可返回该指令，且成功时只能返回该指令。

宏服务只调用一次流程工具，按顺序执行指定分支。首轮变量为 `{"item":"甲","index":1,"count":2}`。子动作照常检查授权，支持断点、单步和停止。正常结束返回总项数，空数组返回 0，跳出循环返回 `null`。

### 在流程中检测条件

在某一项流程声明中加入 `"probe": true`，编辑器会让用户选择[支持轮询的只读动作](#声明条件监测)。以下片段放在 `toolMetadata["local.rmt.flows.v1"]` 中，调用范围与上例相同。

```json
{
  "basic/wait_condition": {
    "probe": true,
    "branches": { "matched": "条件成立", "timeout": "等待超时" }
  }
}
```

这类流程的 `_flow` 额外包含 `matched` 和 `elapsedMs`。首次调用时分别为 `null` 和 `0`。返回 `{"op":"check"}` 后，宏服务校验检测动作，宿主核对调用授权，宏服务再对照该动作的 `condition` 判断结果。紧接着的调用会收到布尔值 `matched`，其他调用中该值为 `null`。从首次检测成功返回开始，`elapsedMs` 表示已过的毫秒数。检测错误会中断执行。

完整检测结果保存在宏执行进程中。至少完成一次 `check` 后才能使用 `useSample`，提前引用会产生可捕获的流程错误。返回 `{"op":"run","branch":"matched","useSample":true}` 可把最近一次检测结果绑定到本轮变量。返回 `{"op":"done","useSample":true}` 可把它作为流程的最终输出。流程工具默认只得到判断结果。只有用户主动在参数或分支回传中引用具体数据时，宏服务才将其传给对应的工具。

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

预装键鼠插件通过 `RMT_INPUT_CONFIG` 读取 `%USERPROFILE%\.rmt\rmt-input.json`，自定义数据目录时读取 `RMT_WORKBENCH_HOME` 下的同名文件。独立客户端可将键鼠服务的环境变量 `RMT_INPUT_CONFIG` 指向配置文件的绝对路径。配置文件使用 UTF-8，修改后重启键鼠服务或工作台。缺少文件时使用以下默认值，文件格式或设备编号错误时拒绝输入。

```json
{
  "mode": "foreground",
  "foreground_backend": "sendinput"
}
```

输入服务每条连接复用一个独立执行进程。连接断开时取消后续动作，用原后端释放已按下的键。执行进程自身异常退出时，存活的服务只对 SendInput 已确认按下、仍处于按下状态且尚未尝试释放的长按键或鼠标按钮做恢复。两个进程同时结束、驱动崩溃或系统调用结果未知时，无法保证释放。请避免在动作期间操作相同的键。

可选驱动默认关闭。程序不会安装驱动、启动外部服务或从工具参数加载 DLL。只在已准备好依赖的机器上添加对应字段。

- **AHI** 使用 Interception 的输出接口。需另行安装驱动，把与程序架构匹配的 DLL 放在键鼠插件的 `bin\drivers\ahi\interception.dll`。整包中的完整相对路径为 `plugins\rmt-input\bin\drivers\ahi\interception.dll`。例如添加 `"ahi": {"keyboard": 1, "mouse": 11}`，使用前请换成本机实际设备编号。键盘范围 1–10，鼠标范围 11–20，可只配置其中一项。重新插拔后需复核编号。
- 多组 AHI 设备可在同一配置文件加入 `"ahi_devices":[{"keyboard":2,"mouse":12},{"keyboard":3}]`。在动作中明确选择 `backend: "ahi"` 和 `ahi_profile: "K2-M12"` 或 `"K3-M0"`。K 表示键盘，M 表示鼠标，0 表示该组合没有此类设备。只接受本机逐组列出的组合，不能跨组拼接。旧的 `ahi` 保留为省略组合时的本机默认值。撤掉组合后原步骤需重新核对，不会改用默认设备。编号不保证热插拔后仍代表同一实体。
- **VIIPER** 需本机已运行 VIIPER 服务并具备 USB/IP 挂载环境。添加 `"viiper": true` 后可选择此方式。服务地址固定为 `127.0.0.1:3242`。需要虚拟设备时按次创建专用总线，结束时尝试清理。若中途断线或无法确认归属，可能留下未清理的总线。

## 在其他客户端中使用

例如将基础插件解压到 `C:\Tools\RMT\rmt-basic\` 后，在其他客户端中添加 stdio 服务，将启动程序设为 `C:\Tools\RMT\rmt-basic\bin\rmt-basic.exe`，参数留空。

连接后通过 `tools/list` 获取当前参数定义。调用 `calculate` 时可传入 `{"expression":"(2+3)*4"}`，`structuredContent` 返回 `{"value":20}`。工具也提供文本结果，图片使用独立的 PNG 内容块。找色结果 `found=false` 表示已完成搜索，执行失败则检查 `isError` 或协议错误。

工具服务以客户端账户权限运行。**请在客户端设置调用授权，尤其是文件、终端和真实键鼠输入。** PowerShell 可访问当前账户有权访问的文件与网络。取消无法撤销已发生的操作。其他客户端需要自行显示计划、收集用户对 `ask_user` 的回答，并控制结果是否发送给模型。按窗口定位的操作先调用 `list_windows`，使用当前连接返回的临时窗口编号。其他客户端使用前台输入前请手动将目标置于前台，窗口变化后请重新定位。

## 独立构建与更新

在源码仓库根目录执行 `npm run build` 或 `npm run build:release`，分别在 `target\debug\plugins\` 或 `target\release\plugins\` 组装预装插件。界面插件版本取自 `plugin.json`，原生工具取自各自的 `Cargo.toml`，原生服务的两份声明必须一致。已有完整构建时，可单独编译某项服务再重新组装，例如更新发布版文件插件。

```powershell
cargo build --locked --release -p rmt-files
node tools/stage-plugins.mjs --release
```

`npm run package:windows` 在 `dist\` 下生成整包，在 `dist\plugins\` 下为随包插件生成独立 ZIP。MCP 工具 ZIP 包含 `plugin.json`、`mcp.json`、`bin\<程序名>.exe` 和本说明。原生服务包含清单、程序和第三方声明。界面插件与整包内对应 ZIP 逐字节相同。打包仅收录指定文件，不包含私下添加的插件、可选驱动和本机数据。

工作台 0.6.0 起优先用[已签名的预装插件包](#独立更新包的制作与签名)，在「更新」里安装和回退。请确认来源、系统和架构匹配。使用 AHI 时需另行放回已核对的 DLL，回退前请移出。

对于其他客户端或需要手动部署的开发环境，退出使用它的客户端，将原插件目录备份到 `plugins\` 以外。将新 ZIP 解压到同名插件目录，例如 `plugins\rmt-input\`，确保 `plugin.json` 就在这一层。重启后检查版本和连接状态。手动部署不经过工作台的签名验证和备份，回退时要自行还原备份目录。

服务使用 [MCP 工具协议](https://modelcontextprotocol.io/specification/latest/server/tools)，第三方服务可自行选择实现语言和 SDK。

### 本机录制草稿

宏服务的可选方法组需要 `macro.v1`、`macro.recordingDrafts` 和宿主提供的页面作用域。只有基础录制时仍可在内存预览。内容可能包括文字、键鼠、插件事件、窗口和画面。持久草稿为本机明文，保存在所选宏服务私有目录的 `recording-drafts` 下，不随宏包导出。保留资料时一并保留，按来源清除资料时一并清除。

1. `macro.recordingDrafts({})` 仅列出 `items` 中的摘要编号、字节数及保存时间（Unix 秒），另给出已用字节、总字节限制和份数限制。单份最多 8 MiB，总计 64 MiB、64 份。
2. `macro.prepareRecordingDraft` 的 `save` 使用本页首次取回后 60 秒内的录制编号和原回执（`action,id,receipt`），不接收工作区改写的正文。`read` 和 `remove` 只传动作与清单中的编号。返回 `review.ticket` 和不含正文的摘要。同页再次准备使旧票据失效。
3. `macro.commitRecordingDraft({ticket})` 须由宿主逐次确认，三分钟内限用一次，保存还受内存保留期约束。成功返回 `action,id`，仅取回时附带 `draft`。结果未知时先查清单，不自动重试。取回不会启动采集、插入或执行，删除不撤销先前已插入的步骤。
