# RMT 文字识别

Windows x64 离线图片指令，使用 RMT 的 RapidOCR 和 PP-OCRv6 tiny。使用工作台提供的 PNG，返回识别文本。插件不主动访问桌面、剪贴板或网络。每次识别单独启动进程，模型冷启动时间计入超时。

将完整的 rmt.rapidocr 目录放到 rmt-desktop.exe 同级的 plugins 目录。重新打开指令库，在「识别」中选择「RMT 文字识别」，指定图片或绑定窗口，可选框选区域，结果写入文本变量。工具页可以选择同一指令处理截图或文件。

插件使用 Rust 原生程序直接调用 DLL，无需安装 Node.js。开发时使用 Windows x64 Rust MSVC 工具链，在 PowerShell 执行本目录的 package.ps1，生成独立插件压缩包并安装到开发版目录。升级时请整体替换旧插件目录。

## 来源

- RapidOcrOnnx.dll 原样取自 RMT 的 Plugins/RapidOcr/64bit。接口参照 RapidAI 和 thqby 的 RapidOcr.ahk（Apache-2.0）。src/main.rs 实现 DLL 调用和工作台输入输出适配。
- models 中的检测模型、识别模型、字典与 LICENSE.txt 取自 RMT 的 Plugins/RapidOcr/ch_models，保持配套使用。
