---
name: rmt-plugin-development
description: 使用独立若梦兔工具包创建、检查、隔离试运行、重载和打包工作台插件，或查询选定项目的能力。
---

以本文件所在目录为工具包根目录。使用 Node.js 22+，所有命令都在 rmt.mjs 后加 --json。仅操作用户指定的项目、依赖和隔离环境。

离线工具请先读[离线文本工具](README.md#离线文本工具)。用 `node rmt.mjs --json init ../lines tool` 创建，依次执行 `check`、`capabilities` 和 `pack`。记录项目修订和 ZIP 摘要。结构通过后仍未执行工具，禁止用 `trial` 代替本机授权。经用户授权后在隔离工作台核对安装预览、拒绝与允许一次的实际结果。无界面版本保持服务键、工具名和参数契约。

验证多提供方时，按[服务提供方与消费方](README.md#服务提供方与消费方)创建 `service-provider` 和 `service-client` 工程。通过 `--json capabilities` 核对契约、操作和候选。请分开记录静态声明、注册结构和实际读数。缺少依赖或安装修订变化时，引导用户核对插件中心的「服务提供方」，不自动改绑或沿用旧权限。

宏动作使用 [action 和 action-alt 模板](README.md#在宏中替换标签动作)。用 `--json compare-actions 原工程 目标工程` 核对两份修订及差异项，向用户展示具体语义、版本、字段与用途变化。先保留原步骤，只有用户确认后才切换。单独核对新目标的授权，未执行的行为不能标为验证通过。

以下流程用于任务计数插件。

1. 从空目录执行 `node rmt.mjs --json init ../meter tasks`。已有项目直接检查。按需读 [类型](plugin.d.ts)、[任务示例](examples/tasks/main.js) 或 [工作区示例](examples/typed/src/main.ts)。用 `node rmt.mjs --json docs tasks.summary` 查询[说明](README.md)。
2. Windows 完整包在创建及修改任务计数后运行 `node rmt.mjs --json checkpoint ../meter`。接手已有目录先读两个源码文件，保留原件，不复制聊天、密钥、授权或会话。工作台可直接打开同一目录，比较、恢复及重载。运行 `node rmt.mjs --json capabilities ../meter`，需要比较服务时追加明确选定的目录。按标识和主版本检查依赖。未绑定时保留用户选择，缺失时按可选依赖降级，未授权时停止对应操作。禁止扫描日常客户端。
3. 运行 `node rmt.mjs --json check ../meter`。仅在 Windows 完整包使用 `node rmt.mjs --json trial ../meter`，保持输入管道打开。逐行读回执，修改标题与版本，发送空行，核对新 revision、session、插件版本、激活与任务订阅。发送 q 换行退出。遇到受阻看 phase，结果未知时先核对现场。
4. `node rmt.mjs --json pack ../meter` 后对输出 ZIP 重做 trial，核对 SHA-256。用户授权的隔离测试工作台中安装同一 ZIP 和 examples/task-demo 示例，启动两项计时，停止一项，等另一项完成，核对 0 → 2 → 1 → 0。向第二个干净环境只交付计数 ZIP。订阅注册成功不能证明实际计数。
5. 记录版本、项目、修订、会话和实测范围。界面内容、截图、外发各自需要单独授权，本入口均不支持。不得把项目正文、密钥或原始日志发给外部模型。
