# 插件开发助手

适用于 Windows 上的若梦兔工作台 0.9.8 及兼容版本。助手通过公开 SDK 运行，独立打包，暂不随工作台预装。使用已打包的插件无需安装 Node.js 或 Rust。

## 安装与第一次导出

1. 打开工作台的「插件中心」，选择 `plugin-studio-1.2.0.zip` 并安装。旧版已启用时先停用旧版。
2. 确认插件来源与权限，再启用。助手带有一个未签名的本机程序 `bin/packager.exe`，会以当前 Windows 用户身份运行。它通过工作台服务接口进行 ZIP 读取和保存。工作台会单独提示启用本机服务。
3. 打开「插件开发」。首次使用时会创建并预览「轻计数」。也可选择「新建」，从随手记、任务计数、空白工作区开始。
4. 修改 `main.js`、`layout.html`、`style.css` 或 `plugin.json`。左侧齿轮修改显示名称、标识和版本，文件列表旁的加号可以添加脚本模块。按 Ctrl+S 保存，按 Ctrl+F 查找，按 Ctrl+Enter 重新预览。
5. 运行「检查项目」，再看预览和控制台。检查包括清单结构、入口、模块与常见权限问题，不能替代实际安装测试。右上角的「SDK 手册」可搜索常用接口与示例。
6. 点击「导出 ZIP」，在 Windows 保存对话框选择一个新文件名。已有文件不会被覆盖。选择「打开插件中心」，安装并启用导出的包。在真实工作台验证交互、权限和服务。升级时保持插件标识不变并提高版本号。

## 用自然语言开发

「AI 开发」可选用工作台已配置的模型。在插件中心检查 AI 服务，需 1.5.0 或更高版本。若需手动升级，请等正在进行的对话结束，停用旧服务，选择新版服务 ZIP 更新并启用，再重启工作台。在「AI 对话」配置模型后，回到助手刷新。没有模型时仍可手动开发。

1. 选「新建插件」并描述目标，例如“做一个专注计时器，可以暂停、重置和休息，记录今天的专注次数”。新建时只使用空白模板，不会发送正在编辑的项目。
2. 选「修改当前项目」可以继续调整已有功能。选「修复问题」时，助手还会附上检查结果和最近一次预览错误。两种操作都会发送当前项目的全部源文件、当前文件名和选区位置。
3. 展开「查看发送内容」核对请求，移除密钥和私人数据再点「生成方案」。请求会发给画面中显示的模型服务，模型提供方可能处理或保留输入。助手不会读写工作台聊天记录，也不会让模型调用工具。
4. 逐文件核对方案及新增权限。选择「仅应用」保存草稿，或在信任代码后选择「应用并预览」。关闭方案不会修改项目。在继续编辑或切换项目前，可用「撤销 AI 修改」恢复上一次修改前的内容。新建插件保存为独立草稿。
5. 预览正常后再导出和安装。模型生成的脚本仍需人工检查。发送、执行、安装是分开的操作。

助手通过 `ctx.services.discover('ai', 1)` 使用[通用单次生成接口](../../docs/服务插件SDK.md#让任意插件调用模型)，仅向 AI 服务申请 `model.assistance`。开发规则、返回结构、文件检查和预览都由助手实现。

## 草稿与预览

草稿保存在助手的本地插件存储，修改后自动保存。不要把密钥写进草稿。重要项目请另存 ZIP。导入同标识的插件会创建独立草稿，不会覆盖原稿。

手动新建自带模板时会直接预览。导入 ZIP、切换项目或重开工作台后需要手动启动预览。请只运行你信任的代码。预览在子页面运行，使用模拟 SDK、临时存储和示例任务。它不提供实际的插件服务、文件及系统操作。重新运行会清空预览数据。运行中的代码如果陷入死循环仍可能影响页面响应。

## 支持范围

本版生成普通界面插件和独立工作区。ZIP 根目录包含 `plugin.json`、`main.js`，可含 `layout.html`、`style.css` 及在清单中声明的同级 JS 模块。源文件须为 UTF-8。导入 ZIP 最大 384 KiB，展开后最多 72 个文件、总计 256 KiB。不编辑带原生服务、子目录、二进制资源或替代工作台的插件。助手自身包含原生服务，无法用助手直接导入自身。

## 独立打包

在仓库根目录打开 Windows PowerShell 5.1，使用系统自带的 .NET Framework 和 `tar.exe` 执行下列命令。助手包含由 `StudioPackages.cs` 编译的本机服务，通用的 `package:ui-plugin` 命令会漏掉该程序。

```powershell
$ErrorActionPreference = 'Stop'
node tools/check-release-versions.mjs --only plugin-studio
if ($LASTEXITCODE -ne 0) { throw "版本检查失败" }
$root = (Resolve-Path 'packs/plugin-studio').Path
$manifest = Get-Content -LiteralPath "$root/plugin.json" -Raw -Encoding UTF8 | ConvertFrom-Json
$out = Join-Path (Get-Location).Path "dist/plugin-studio/$([guid]::NewGuid())"
$bin = New-Item -ItemType Directory -Path "$out/bin" -Force
$src = Get-Content -LiteralPath "$root/StudioPackages.cs" -Raw -Encoding UTF8
$refs = @('System.dll','System.Core.dll','System.Web.Extensions.dll','System.IO.Compression.dll','System.Windows.Forms.dll','System.Drawing.dll')
Add-Type -TypeDefinition $src -ReferencedAssemblies $refs -OutputType ConsoleApplication -OutputAssembly (Join-Path $bin.FullName 'packager.exe')
$zip = Join-Path $out "plugin-studio-$($manifest.version).zip"
$modules = $manifest.extensions.'local.rmt.workbench'.frontend.modules
tar.exe -a -cf $zip -C $root plugin.json main.js layout.html style.css @modules -C $out bin/packager.exe
if ($LASTEXITCODE) { throw '打包失败' }
Get-Item -LiteralPath $zip | Select-Object -ExpandProperty FullName
```
