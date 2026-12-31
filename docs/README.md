# Workbench 仓库导览

[使用工作台](../README.md) · [现行架构](工作台架构.md) · [开发插件](插件开发.md) · [产品路线](产品开发路线.md) · [开发规格与验收](插件开发与自动化规格.md)

工作台由宿主、可替换的外壳和独立插件组成。当前主场景是本地自动化。桌面和无界面入口共用宿主核心，同一账户的同一安装环境一次只运行一个客户端。后续开发进度见[总规格工单 #1](https://github.com/RMT-and-Her-Friends/Workbench/issues/1)。

## 按功能找代码

| 要查的问题 | 从这里开始 | 对照资料 |
| --- | --- | --- |
| 启动时怎样选择桌面或无界面入口 | [程序入口](../src/main.rs) → [桌面窗口](../src/window.rs) 或 [无界面命令](../src/host/commands.rs)，两者共用[会话](../src/session.rs) | [无界面管理](工作台架构.md#无界面管理) |
| 外壳和工作区怎样加载 | [宿主界面加载](../src/frontend.rs) · [默认外壳](../packs/workbench/) · [界面组件](../ui/kit/) · [恢复页](../src/recovery/) | [界面隔离](domain/platform/adr/0002-shell-and-workspace-isolation.md) · [外壳切换](domain/platform/adr/0005-shell-switch-and-recovery.md) |
| 插件能否运行、数据归谁 | [安装](../src/plugins/install.rs) · [执行确认](../src/plugins/execution.rs) · [服务存储](../src/plugins/service_storage.rs) · [工作区资料](../src/plugins/workspace_data.rs) | [资料归属与清除](工具授权与迁移.md#插件资料的归属与清除) |
| 怎样选择服务、调用工具 | [服务发现](../src/services/discovery.rs) · [服务转发](../src/services/broker.rs) · [MCP](../src/mcp.rs) · [工具授权](../src/tool_grants.rs) | [工具授权与迁移](工具授权与迁移.md) · [提供方与连接隔离](服务插件SDK.md#同一契约的多个实现) · [共享进程](服务插件SDK.md#同包提供多项服务) |
| 任务由谁运行、展示和停止 | [任务登记](../src/host/tasks/admission.rs) · [宿主任务管理](../src/host/tasks.rs) · [任务中心](../packs/task-center/) · [灵动岛](../packs/island/) | [任务控制](服务插件SDK.md#登记与核对任务) · [停用与收尾](服务插件SDK.md#等待任务收尾后停用) |
| 宏如何保存、触发和执行 | [宏编辑器](../packs/macro/) → [宏服务契约](../packs/macro-service/plugin.json) → [宏库、录制与触发](../packs/macro-service/macros/) → [执行引擎](../packs/macro-service/macro_engine/) | [宏设计](宏设计.md) · [公开契约](宏设计.md#宏服务公开契约) · [宏库恢复](宏设计.md#宏库持久化与恢复) |
| 工具写入后失联，如何核对结果 | [操作记录](../src/mcp/operations.rs) · [宏失败处理](../packs/macro-service/macro_engine/failure.rs) | [写操作与核对](服务插件SDK.md#写操作与核对) · [工具委托](服务插件SDK.md#逐次确认的工具委托) |
| 发行、升级与回退如何核对文件 | [组装插件](../tools/stage-plugins.mjs) · [Windows 打包](../tools/package-windows.mjs) · [更新检查](../src/updates.rs) · [升级器](../src/bin/rmt-updater.rs) | [版本交付](版本交付.md) · [发行文件归属](版本交付.md#目标发行文件清单) · [在线分发](在线分发.md) |

## 开发一个插件

先选最接近目标的[示例](../packs/examples/)。示例的[许可](../packs/examples/LICENSE)与[仓库主许可](../LICENSE)分别维护。

| 目标 | 可运行示例 | 接口与说明 |
| --- | --- | --- |
| 增加工具或事件 | [文本统计](../packs/examples/text-utils/) · [文件事件](../packs/examples/file-events/) | [插件开发](插件开发.md) · [工具与宏动作](../packs/README.md) |
| 提供或调用后台服务 | [回声服务](../packs/examples/service-provider/) · [调用方](../packs/examples/service-client/) | [服务插件 SDK](服务插件SDK.md) · [Node.js](../sdk/service.mjs) · [Rust](../sdk/native/) |
| 上报任务和响应控制 | [任务示例](../packs/examples/task-demo/) | [插件入口](../sdk/plugin.mjs) · [任务接口](../sdk/tasks.mjs) · [示例打包](../tests/helpers/task-demo-archive.mjs) |
| 开发界面或替换外壳 | [调用宏服务的界面](../packs/examples/alternative/) · [精简外壳](../packs/examples/compact-workbench/) | [工作区接口](../sdk/workspace.js) · [外壳接口](../sdk/shell.js) |

[插件开发助手](../packs/plugin-studio/README.md)单独安装，提供模板、检查、模拟预览和 ZIP 导出。真实宿主安装与运行见[独立插件验收指南](独立插件验收指南.md)。界面隔离与本地进程的权限分开看，原生程序和脚本以当前系统账户运行，宿主的工具授权只约束通过工作台发起的调用。

## 哪些内容随 Windows 交付

[Cargo 工作区](../Cargo.toml)确定 Rust 编译范围。[共享库](../crates/)包含协议、运行库、服务与工具契约等。`packs/` 也包含 [窗口](../packs/window/)、[路径](../packs/local-path/)等支持库。核对预装范围时看以下清单。

| 组合 | 来源 | 交付内容 |
| --- | --- | --- |
| 完整包 | [工具](../packs/bundled.json) · [服务](../packs/services.json) · [界面](../packs/frontend.json) | 12 个 MCP 工具包、宏服务、默认外壳、宏工作区、任务中心和灵动岛，共 17 个插件。预装后仍需按权限流程启用 |
| 最小包 | [打包选项](../tools/package-windows.mjs) | 宿主、升级器、运行库及许可说明，无默认外壳或预装插件。`--minimal-only` 只生成最小包，`--minimal` 同时生成两种包 |
| 单独安装 | [可选插件组装](../tools/stage-optional.mjs) · [界面插件打包](../tools/stage-plugins.mjs) | 网页读取、表格、浏览器可分别安装。插件开发助手和[构建测试插件](../packs/build-test/)也单独打包 |

具体交付文件以目标包的 `rmt-version.json` 为准。Windows 上的[本地打包](../tools/本地打包.cmd)调用[本地构建脚本](../tools/build-local.py)，[制作安装包](../tools/制作安装包.cmd)用已有的本地签名包[生成安装程序](../tools/installer/build.py)。

默认构建目录 `target/`、本地交付目录 `dist/` 和本机配置 `.env` 由 [Git 忽略规则](../.gitignore)排除。

## 开发工具

[tools/](../tools/) 根目录保留构建、验证、打包和发行命令的入口。常用命令见 [package.json](../package.json)，从仓库根目录执行。下表用于定位各命令依赖的代码和数据。

| 目录 | 主要职责 |
| --- | --- |
| [build/](../tools/build/) | 为两个打包入口提供[共用的 Python 启动脚本](../tools/build/run-python.cmd)，收集工作区资源和 Windows 运行库，生成许可说明，打包宿主和本地套件 |
| [checks/](../tools/checks/) | 按改动选测，检查脚本语法、界面模块依赖和桌面占用 |
| [release/](../tools/release/) | 计算发行文件指纹、对比契约、维护版本基线和升级范围，提供本地签名辅助代码与发行公钥 |
| [ci/](../tools/ci/) | 供 GitHub Actions 核对签名密钥、签名和准备发行草稿 |
| [sandbox/](../tools/sandbox/) | 准备输入测试程序，提供 Windows 沙盒内执行的脚本 |
| [installer/](../tools/installer/) | 构建 Windows 安装程序并验证安装和卸载 |

独立插件的精简构建只复制[用例列出的工具文件](../tests/helpers/independent-ui.mjs)。修改打包依赖时，同步核对这份清单，并按[独立插件验收指南](独立插件验收指南.md)检查精简副本。

## 测试与验收

- [统一测试指南](统一测试指南.md)按改动选择测试，说明独立桌面、输入设备、发行与升级所需条件。测试文件按[用途分目录](统一测试指南.md#测试目录)，持续集成配置见 [workflows](../.github/workflows/)。
- [独立插件验收指南](独立插件验收指南.md)提供作者自查清单和宿主独立构建、安装、任务控制及升级示例。

## 查设计和计划

- **现行行为**　先看[工作台架构](工作台架构.md)和对应插件清单。[领域索引](../GLOSSARY-MAP.md)收录术语和架构决策。
- **后续计划**　[产品开发路线](产品开发路线.md)列出插件试运行、权限、隔离和自动化的优先级。工单遵循[仓库协作规则](../AGENTS.md)。
- **自动化辅助**　设计原则见[全局决策 0005](adr/0005-business-assistance-and-adapters.md)。[本地辅助](../packs/macro-service/assistance/)由宏服务提供，见[宏辅助与建议采纳](宏设计.md#宏辅助与建议采纳)。`rmt-conversation` 是[任务协作工具](../packs/conversation/)，当前发行不含聊天工作区、模型服务或独立智能体。
