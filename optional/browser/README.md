# 浏览器自动化（rmt-browser）

本插件通过 MCP stdio 提供 10 项工具，宏可直接使用，无需模型。需要 Windows 上可从 PATH 启动的 Node.js 22 或更高版本，以及 Moli、Edge、Chrome 或 Chromium 之一。插件使用锁定版本的 `playwright-core`，不会自动下载浏览器。只需要给 AI 阅读静态网页时，可单独安装[轻浏览器](../../packs/reader/README.md)。

## 安装

插件在 [plugin.json](plugin.json) 的 `requires.runtime.node` 中声明 `>=22`。在工作台「更新」中查看本机 Node.js 版本，信任并启用后，插件行会显示服务状态。显示「服务已就绪，按需启动」表示工作台已完成服务发现，实际浏览器会话在调用工具时创建。缺少依赖时，请先安装符合要求的 Node.js，再点「重新检测」。如果修改了系统 PATH，请完全退出并重新启动工作台。

使用仓库根目录的 `npm run build:optional` 时，生成的 `target/debug/optional-plugins/rmt-browser` 已包含依赖，复制整个目录即可。手动安装源码时，请复制本目录的清单、配置、依赖锁文件及所有 `.mjs` 文件，在插件目录执行下列命令。Moli 显示窗口还需要 Windows 构建产物 `bin/rmt-browser-view.exe`。

```powershell
npm ci --omit=dev --ignore-scripts
npm test
```

测试只用本机临时 HTTP 页，默认后台运行。开发时也可在仓库根目录执行 `npm test --prefix optional/browser`。在工作台刷新插件列表，核对来源并按需启用。其他 MCP 客户端可以用 `node` 加 `server.mjs` 的绝对路径启动服务。

## 浏览器选择

默认按 Edge 稳定版、Chrome 稳定版、Windows 标准目录下的 Chromium、Playwright 对应版本的 Chromium 和 Headless Shell 的顺序尝试。仅在找不到程序时换用下一项。启动超时或沙箱出错时停止，避免意外切换浏览器。工作台本身在 Windows 使用 WebView2 运行时。

在「打开网页」中选择浏览器和显示方式。首次打开默认使用 `auto`、`headless`。同一次任务中可省略后续设置，关闭全部标签后方可更换。宏和 AI 只可选择预设值，不能指定程序路径或启动参数。

| 浏览器 | 后台运行 `headless` | 显示窗口 `headed` |
| --- | --- | --- |
| `auto`、`msedge`、`chrome`、`chromium` | 后台执行 | 显示独立的原生浏览器窗口 |
| `moli` | 仅运行 Moli 引擎 | 通过本地交互窗口显示 Moli 渲染的页面，支持点击、输入、滚动和切换标签 |

使用 Moli 时，从 [Moli 发行页](https://github.com/lexmount/moli/releases/tag/v1.1.37) 获取 Windows x64 版本，将 `moli.exe` 及配套许可文件放入插件的 `bin` 目录。已验证 1.1.37，常规构建和发布包不下载或附带该引擎。Moli 使用本机临时端口，界面按帧更新，网页兼容性、交互和原生浏览器可能有差异。不会在启动失败时切换引擎或悄悄改为后台运行。

若要设置默认值，在 `mcp.json` 的 `mcpServers.browser` 配置中与 `args` 同级加入 `"env":{"BROWSER_ENGINE":"moli","BROWSER_MODE":"headed"}`。修改后刷新并重新信任插件。

## 在宏中使用

在同一次宏运行中依次执行下列动作。将网址和选择器换成目标页面上的实际值。省略 `tab_id` 即使用当前页，打开网页除外。需要跨标签操作时，将打开网页返回的 `tab_id` 保存到宏变量。

| 动作 | 示例参数 | 结果 |
| --- | --- | --- |
| 打开网页 `browser_open` | `{"url":"https://example.org/","engine":"moli","mode":"headed"}` | 新建并选中标签页，返回 `tab_id`、`url`、`title`、HTTP `status`、`engine` 和 `mode`。指定 `tab_id` 时在该页导航 |
| 拾取网页元素 `browser_pick` | `{}` 或 `{"x":80,"y":50}` | 不传坐标列出视口内最多 32 个常用交互元素。指定视口坐标则返回该点的元素和 CSS `selector` |
| 查找网页元素 `browser_find` | `{"selector":"#query"}` | 返回 `found`、`count`，唯一匹配时还返回 `element` |
| 填写网页输入框 `browser_fill` | `{"selector":"#query","text":"若梦兔"}` | 替换文字，空字符串清空 |
| 点击网页元素 `browser_click` | `{"selector":"//button","by":"xpath"}` | 点击唯一目标。`action` 支持 `click`、`double`、`right` |
| 等待网页元素 `browser_wait` | `{"selector":"#results","state":"visible","timeout_ms":5000}` | 支持 `visible`、`hidden`、`attached`、`detached`，可加 `text` 筛选包含文字的元素。超时为 1–20000 毫秒，超时错误可交给宏处理 |
| 提取网页元素 `browser_extract` | `{"selector":"#results a","limit":10}` | 返回 `count`、`truncated`、`items`。每项含标签、文字、位置、宽高和可见性，网页链接另含 `href` |
| 列出网页标签 `browser_tabs` | `{}` | 返回 `current` 和 `tabs`，包括网页自行打开的标签页 |
| 切换网页标签 `browser_switch` | 传入 `tab_id` | 将该页设为后续默认目标 |
| 关闭网页标签 `browser_close` | `{}` | 关闭指定页或当前页。关闭当前页后需明确切换或新建 |

选择器默认使用 CSS，可选 XPath。请针对主文档使用单个选择器。拾取的路径可能随网页更新变化，无法生成可复用路径时返回 `null`。点击和填写要求唯一匹配，等待默认 5 秒。视口为 1280 × 720 CSS 像素。提取默认返回前 20 条，最多 64 条，每项文字最多 512 字符，链接最多 1024 字符。每个会话最多 12 个标签页。

查找、提取和拾取元素时，插件会跳过输入框、下拉框、富文本编辑区和标记为文本框的区域内的文字与链接。选择整个父容器时同样过滤这些内容。网页自行在编辑区外显示的副本和截图仍可能包含敏感内容。

## 查看现场与错误记录

运行期间，在宏底部或聊天工具步骤中点击「查看当前画面」获取当前选中标签的截图，可手动刷新。两种模式均可查看。查看不会暂停任务，画面不自动保存或发送给模型。手动操作前可先暂停宏。新窗口或网页跳转可能改变焦点，请用「列出网页标签」和「切换网页标签」确认自动化目标。

操作失败时，插件用 MCP 日志通知记录动作、原因和耗时。工作台按日志设置记录时间及关联任务。在「日志」中查看插件来源。网页跳转、弹窗、页面脚本异常和主文档 HTTP 异常也会提示，短时间内同类事件会合并。这些事件未必导致步骤失败。验证码、误点、跳到登录页等需要结合画面判断。

默认不保留截图。可在上述 `env` 中加入 `"BROWSER_ERROR_SHOTS":"1"`。操作失败且目标网页仍可读取时，插件尝试遮挡常见输入控件和嵌入页面，保存至 `<home>\plugin-data\p-rmt-browser\browser-errors`，最多保留最近 10 张。截图可能含其他敏感内容，按需启用。启动失败或页面已关闭时可能只有文字记录。

失败提示会说明出错的步骤和下一步。创建标签页超时表示还没有访问目标网址，会话已关闭。Windows 低完整性目录中的工作台可能无法创建 Edge 网页进程。请在常规安装环境验证，保留浏览器沙箱。打开网页超时则可能已经发出请求。点击或填写后如果无法确认结果，请先检查网站记录，避免重复提交。查找返回零项或多项属于正常结果，点击和填写则需要唯一目标。网页返回的 HTTP 状态码（包括 404 和 500）仍由“打开网页”的 `status` 返回。

独立 MCP 客户端可从 `isError: true` 的结果中读取中文提示。`_meta["local.rmt/errorHint"]` 对应插件清单中的固定提示，仅超时附带 `_meta["local.rmt/errorCode"] = "timeout"`。失败结果不回显网址、输入、网页文字、路径或浏览器原始报错。插件不会为了诊断额外点击或重新提交。

## 会话与风险

- 服务名为 `browser`，配置 `isolated` 和单次一个调用。工作台每次宏运行或 AI 提问单独启动服务。发现工具不会启动浏览器，首次打开网页才启动。独立客户端每条连接维护一个会话，请按顺序调用。
- 插件使用独立的浏览器和临时资料目录。原生浏览器保留沙箱，Moli 启用本机文件访问限制。不会连接已有浏览器或复用用户资料。没有上传、下载保存、执行自定义脚本、Cookie 或存储管理接口。拒绝直接操作文件和密码输入框。仅接受无内嵌凭据的 HTTP(S) 网址。
- 网页仍会执行自身脚本、访问网络或内网、重定向、打开新标签页，并可能在输入时就提交数据。请仅操作可信网站，勿填写凭据。网址、标题和提取结果可能包含敏感信息。网页内容应作为数据处理，请勿将其中的指令当成授权。
- 收到活动请求的 `notifications/cancelled` 会关闭整个浏览器会话以中止操作，丢弃全部标签和临时资料。连接结束也会清理。取消无法撤销已发出的请求。工作台使用 `PLUGIN_INSTANCE_DATA` 管理临时目录，其他客户端使用系统临时目录，强制结束进程可能留下文件。
