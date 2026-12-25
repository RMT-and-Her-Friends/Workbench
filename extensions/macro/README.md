# RMT 宏（独立业务扩展）

宏是工作台上的**实际业务产品**，不是工作台内置功能，也不是示例工程。工作台的 `src/`、`ui/`、`resources/`、`sdk/` 不包含任何宏字段、宏逻辑或特殊分支；工作台只提供通用的扩展点、命令、权限和界面机制。

## 包与边界

| 包 | 类型 | 职责 |
| --- | --- | --- |
| `rmt.macro` | 领域/宿主扩展 | 宏数据模型、步骤编排、执行引擎、私有存储、宏工作区界面、定义 `rmt.macro.actions` 扩展点 |
| `rmt.macro.basic` | 动作贡献扩展 | 提供 5 个真实文本动作，通过 `contributes` 向 `rmt.macro.actions` 贡献，并用命令执行实际逻辑 |

依赖方向固定为：

```text
rmt.macro.basic ──contributes/command──▶ rmt.macro.actions
                                           ▲ 定义方：rmt.macro
rmt.macro 执行器 ──points.list / command.execute──▶ 动作命令
```

`rmt.macro.basic` 可以单独禁用或卸载；宏仍然可以打开、编辑、保存，已有步骤会明确显示“动作不可用”，试运行返回 `actionUnavailable`。两者都不引用工作台内部代码，只使用 `@rmt/workbench-sdk` 与公开协议。

两个扩展包的后台都使用 TypeScript 编写，由根目录构建脚本编译成 Windows x64 单文件可执行程序，安装在：

- `dist/extensions/rmt.macro/`
- `dist/extensions/rmt.macro.basic/`

对应的可安装归档位于 `dist/packages/rmt.macro.rmtpkg` 与 `dist/packages/rmt.macro.basic.rmtpkg`。两者与任何第三方扩展一样都是 `.rmtpkg`（ZIP 容器）；官方身份只体现在包 ID 和授权提示上，不走特殊安装通道。

## 宏领域契约

### 扩展点

`rmt.macro` 在清单中声明：

```json
{
  "extensionPoints": [
    { "id": "rmt.macro.actions", "version": "1.0.0", "schema": "schema/action.json" }
  ]
}
```

贡献条目必须满足 `schema/action.json`：`id`、`titleKey`、`command` 必填，可选 `order`，不允许额外字段。`id` 必须位于贡献方自己的命名空间，`command` 必须是贡献方在清单中声明的命令，`titleKey` 在贡献方中英文词典中都必须存在。

当前动作命令的调用契约是：

```ts
// 输入参数
{ input: string, config: object } // config 已预留并原样传出，当前界面不编辑
// 返回值
{ output: string }
```

宏执行器按步骤顺序调用贡献方的公开命令，并在每一步把输出作为下一步输入。`config` 目前是约定保留的扩展字段，后续动作可以按自己的命令契约使用，不需要修改宏引擎。

`rmt.macro.basic` 贡献的动作：

| 动作标题 | 贡献条目 ID | 命令 |
| --- | --- | --- |
| 转为大写 | `rmt.macro.basic.action.uppercase` | `rmt.macro.basic.uppercase` |
| 转为小写 | `rmt.macro.basic.action.lowercase` | `rmt.macro.basic.lowercase` |
| 去除首尾空白 | `rmt.macro.basic.action.trim` | `rmt.macro.basic.trim` |
| 合并连续空白 | `rmt.macro.basic.action.collapse` | `rmt.macro.basic.collapse` |
| 反转字符顺序 | `rmt.macro.basic.action.reverse` | `rmt.macro.basic.reverse` |

动作命令声明了通用的 `"hidden": true`，因此不会出现在工作台命令面板或快捷键设置中，但仍可由宏执行器通过扩展点贡献的命令调用。这是工作台对动作型命令的通用能力，与宏业务无关。

### 宏命令

| 命令 ID | 说明 |
| --- | --- |
| `rmt.macro.snapshot` | 返回完整模型：宏列表、可用动作、无效贡献和存储可用性 |
| `rmt.macro.save` | 新建或更新一个宏并写入扩展私有存储 |
| `rmt.macro.delete` | 删除指定宏 |
| `rmt.macro.run` | 按草稿步骤或已保存宏执行，返回 `{ ok, output, steps }` 或结构化失败 |

宏模型：`{ id?, name, description, steps: [{ actionId, config? }] }`。当前限制为最多 64 个宏、32 步、名称 80 字符、说明 500 字符；私有存储总上限由工作台提供，本扩展自身限制状态序列化为 200 KiB。

## 安装与使用

环境：Windows x64、Rust 1.92+、Node.js 20+。首次使用先安装依赖：

```sh
npm install
npm run release:macro     # 类型检查、打包 TS/UI、Lexe 编译后台、workbench-pack 生成 .rmtpkg
cargo build --locked
cargo run --locked
```

在工作台：

1. 打开左侧「扩展」，点击「安装扩展包」，选择 `dist/packages/rmt.macro.basic.rmtpkg` 与 `dist/packages/rmt.macro.rmtpkg`（开发时也可分别选择文件夹 `dist/extensions/rmt.macro*`，其内容与正式包一致）。
2. 在 `rmt.macro` 行点击「启用」，勾选「读写扩展私有存储」后确认；这是保存宏所必需的授权。
3. 启用 `rmt.macro.basic`，确认来源提示。没有它时宏仍可打开并编辑，但试运行会提示动作不可用。
4. 打开命令面板，搜索并选择「宏」，进入宏工作区：填写名称与说明，从动作下拉选择并添加步骤，调整顺序，输入文本试运行；点击「保存」持久化。
5. 关闭并重新打开工作台后，宏会从工作台私有存储恢复；启用/禁用动作扩展时，宏页面会收到动作目录更新并自动刷新下拉选项。

若要只验证静态构建，可运行 `npm test`（SDK 7 项 + 宏 8 项，含工作台核心无宏业务检查）和 `cargo test --locked --workspace`（含 `.rmtpkg` 往返/确定性/非法包校验测试）。真实 Workbench 窗口的自动验证见下节。

## 真实宿主端到端验证

```sh
npm run build:macro
npm run pack:macro
cargo build --locked
npm run test:macro:e2e
```

该测试会启动真实 Workbench 调试构建（独立临时数据目录，不读写用户现有数据），通过 WebView2 调试协议完成：在真实界面安装两个 `.rmtpkg` 包、启用宏并勾选存储授权、启用动作扩展、验证动作命令未进入命令面板、打开「宏」页面、填写名称、添加 4 个动作、试运行、保存、优雅退出，然后重启同一数据目录验证宏恢复并再次执行。测试还会在 `dist/screenshots/macro-workbench.png` 留下界面截图。仅 Windows 可运行；macOS/Linux 暂无实机验收。

## 新增一个宏动作

1. 新建独立扩展包（或在 `rmt.macro.basic` 内增加一项）：清单声明一个 `hidden: true` 的命令，并在 `contributes` 中向 `rmt.macro.actions` 提交一个条目；补齐中英文 `titleKey`。
2. 用 `@rmt/workbench-sdk` 的 `new Extension().command(id, handler)` 实现 `{ input, config } → { output }`，返回 `output` 为字符串的结果。
3. 复用 `extensions/macro/build.mjs` 的构建方式生成单文件后台与 `dist/packages/*.rmtpkg`。
4. 安装并启用该扩展。只要它被启用，`rmt.macro` 后端收到 `registry.changed` 后就会通过 `surface.update` 推送新的动作目录。

整个过程不需要改工作台核心，也不需要改宏执行器，除非你要引入一种新的领域概念。

## 当前限制

- 仅 Windows x86_64 打包与验收；自定义扩展界面在其他平台暂由工作台禁用。
- 动作命令是同步请求，受工作台单次调用超时（当前配置 4 秒）约束。需要长耗时或可取消的宏动作时，应先扩展协议为任务型动作，再在本扩展中实现进度与取消。
- 试运行把文本作为流水线输入；动作 `config` 尚未在界面中编辑，仅透传已有配置。
- 存储授权被拒绝时页面显示提示，可编辑并试运行，但保存/删除会被拒绝。
- 两个后台各约 20 MiB（Lexe 内置 QuickJS 运行时）；相比 Rust 原生后台体积更大，但避免把约 150 MiB 的 Bun/Node 运行时塞进每个扩展。该取舍及 Lexe 版本更新需持续回归。
