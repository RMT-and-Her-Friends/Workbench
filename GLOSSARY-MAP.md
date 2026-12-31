# Workbench 领域词汇表索引

本页按领域索引术语和架构决策。现行实现见[工作台架构](docs/工作台架构.md)，后续计划见[产品开发路线](docs/产品开发路线.md)。

## 领域

- [平台](docs/domain/platform/GLOSSARY.md)管理插件的安装、激活、工作台外壳、任务、授权与恢复。
- [宏](docs/domain/macro/GLOSSARY.md)涵盖宏编辑器和宏服务，负责宏库、触发和执行。

[插件开发](docs/domain/platform/GLOSSARY.md#插件开发)涵盖内置与外部 Agent、开发检查点。项目接续、试运行和手动开发见[插件开发路线](docs/产品开发路线.md#插件开发-agent)。

## 领域关系

### 宿主、客户端与委托

- **宿主核心**在同一账户、同一安装环境中由一个**本地客户端**独占。桌面与无界面入口互斥。同一会话可以有多个工作区和后台任务。
- **工作台外壳**安排布局和导航。**界面运行环境**负责挂载和通信。工作区保存业务草稿，原工作区重连与跨工作区交互接管分别核对。
- 平台分开核对**安装修订**、**激活实例**和**运行实例**。**提供方绑定**不会授予执行资格。**任务登记回执**只证明任务已被接纳，操作效果与结果可读范围另行核对。
- 工具调用逐层核对来源、用途、目标和可委托范围。读取技能、自动选用技能、执行工具和外发结果分别授权。业务插件解释技能和工具结果。
- [自动化预授权](docs/domain/platform/GLOSSARY.md#工具与确认)将插件信任、能力授权和自动化授权集中展示。宏服务解释触发条件和步骤，宿主按实际调用逐次核对范围。
- 各业务领域维护自己的**历史数据契约**。卸载插件或更改运行策略后，仍按保存时的契约读取历史。旧记录不能恢复授权或证明操作可安全重试。

### 宏、动作提供方与输入服务

- [宏辅助](docs/宏设计.md#宏辅助与建议采纳)围绕具体自动化任务提供建议。用户决定是否采纳，宏服务校验变更。请求建议不授予执行权限。
- 平台负责**共享热键**的订阅和通知。宏服务管理**全局控制热键**和**热键触发规则**，负责手势、**触发规则顺序**和**同宏并发上限**。关闭编辑器不终止宏服务的后台触发。
- 平台提供通用的**插件设置入口**。宏插件负责**宏设置**、**文件夹默认设置**和**宏属性**。动作提供方通过宏的**领域契约**声明**可继承参数**。
- 平台按通用生命周期启动后台服务。宏服务独立加载配置、核对依赖与权限、恢复暂停状态和调度触发，编辑器连接后读取现有状态。**编辑草稿**只影响相关宏的自动启动。
- **标准动作**由相应的**领域契约**定义，宿主无需维护动作清单。宏领域定义**动作扩展**的接入方式，官方与第三方提供方使用相同入口。
- **目标定位**和后续动作可选择不同的**能力提供方**，取得**定位结果**并不授予执行后续动作的权限。
- 宏服务保留**动作定义快照**和**受管资源**。动作提供方卸载后仍可编辑和迁移宏，更换提供方须重新核对**提供方绑定**与授权。
- 宏服务根据**关联预设**和默认设置确定本次使用的参数。平台按实际**工具效果**核对授权，参数继承、预设关联和宏包导入都不授予新权限。
- 宏服务持有**录制会话**和**录制草稿**。平台核对**持续状态提示**是否可用，宏服务负责在提示无法维持时停止采集。其他工作区控制原会话遵循**业务交互接管**的规则。
- 宏的**输入后端**与平台的**能力提供方**含义不同。一个提供方可以支持多种输入后端，多个提供方也可以实现同一种按键动作。
- 同键规则各自维护**停止归属**。宏服务按**宏重试策略**处理普通故障，**忽略失败**与**结果未知时继续**分开设置。没有可信依据时不能把提供方自报未生效当成未发出。

## 跨领域架构决策

本页所列架构决策包括历次讨论确认的设计和受托补齐的细则。决策记录本身不代表已实现或已通过验收。

- [0001　区分安装修订、激活实例和运行实例](docs/adr/0001-installation-activation-run.md)
- [0002　插件数据归属独立于包名和执行授权](docs/adr/0002-plugin-data-ownership.md)
- [0003　区分原工作区重连和跨工作区业务交互接管](docs/adr/0003-workspace-reconnection-and-handover.md)
- [0004　分别管理工具执行授权、业务解释和数据外发](docs/adr/0004-tool-execution-and-disclosure.md)
- [0005　以自动化任务为核心的业务辅助与可替换适配插件](docs/adr/0005-business-assistance-and-adapters.md)
- [0006　历史数据契约独立于当前运行策略](docs/adr/0006-historical-data-contracts.md)
- [0007　工具恢复保障、外部操作结果与任务状态分离](docs/adr/0007-operation-evidence-and-recovery.md)
- [0008　委托范围逐层收窄，结果按用途交付](docs/adr/0008-delegation-and-result-access.md)
- [0009　内置与外部 Agent 通过同一源码目录接续插件开发](docs/adr/0009-workbench-agents.md)
- [0010　插件清单声明对外贡献，SDK 连接业务实现](docs/adr/0010-plugin-contributions-and-sdk.md)
- [0011　在启用自动化时确认范围，执行时逐次核对](docs/adr/0011-automation-preauthorization.md)
- [0012　自动检查依赖和更新，保留用户的安装与数据选择](docs/adr/0012-plugin-lifecycle-and-recovery.md)

## 平台领域架构决策

- [Platform-0001　宿主核心独立于工作台外壳和客户端](docs/domain/platform/adr/0001-core-and-clients.md)
- [Platform-0002　隔离工作台外壳、工作区和界面运行环境](docs/domain/platform/adr/0002-shell-and-workspace-isolation.md)
- [Platform-0003　多提供方并存、显式绑定与契约版本管理](docs/domain/platform/adr/0003-providers-and-contract-versions.md)
- [Platform-0004　分离任务生产、状态管理、展示与交互权限](docs/domain/platform/adr/0004-task-ownership-and-interaction.md)
- [Platform-0005　外壳热切换、试运行与独立恢复](docs/domain/platform/adr/0005-shell-switch-and-recovery.md)
- [Platform-0006　无界面运行与统一命令入口](docs/domain/platform/adr/0006-headless-and-commands.md)
- [Platform-0007　技能目录、正文和使用范围分别管理](docs/domain/platform/adr/0007-skill-access-and-versioning.md)
- [Platform-0008　任务登记和停用等待由宿主核心协调](docs/domain/platform/adr/0008-task-admission-and-draining.md)

## 宏领域架构决策

- [Macro-0001　动作契约独立于具体提供方](docs/domain/macro/adr/0001-action-contracts-and-providers.md)
- [Macro-0002　配置逐项继承，运行实例保留启动时的选择](docs/domain/macro/adr/0002-settings-and-running-instances.md)
- [Macro-0003　共享热键、跨宏并行与同宏并发上限](docs/domain/macro/adr/0003-shared-hotkeys-and-concurrency.md)
- [Macro-0004　分开管理录制采集、事件、转换和正式步骤](docs/domain/macro/adr/0004-recording-and-action-conversion.md)
- [Macro-0005　宏定义、动作快照和资源独立于插件生命周期](docs/domain/macro/adr/0005-macro-data-and-resource-lifetime.md)
- [Macro-0006　重试、忽略失败和结果未知时继续分别决定](docs/domain/macro/adr/0006-failure-and-retry.md)
