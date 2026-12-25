# RMT 工作台

工作台提供可拆卸的界面和通用交互。Rust 管理原生窗口、系统托盘和工作台自身的状态，系统 WebView 承载页面、视图、命令和布局。业务功能由扩展提供。当前可以在没有业务扩展的情况下独立运行。

## 启动

在本目录使用 Rust 1.92 或更高版本及对应平台的编译工具链。

```sh
cargo run --locked
```

Windows 使用 WebView2，macOS 使用系统 WebKit，Linux 需要 GTK、WebKitGTK 和支持 AppIndicator 的托盘环境。V2 实机验收范围为 Windows。macOS 和 Linux 仍待实机验证，自定义扩展界面在这两个平台暂时关闭。

有窗口隐藏在托盘时，再次启动会优先唤回它。原窗口显示后由页面确认。若 3 秒内没有收到确认，新进程会尝试打开独立窗口并提示。可用 `cargo run --locked -- --new-window` 明确打开独立窗口。第二个及后续窗口会显示编号。

## 操作

- 打开「扩展」，可安装本地 `.rmtpkg` 扩展包（ZIP 容器，官方与第三方统一格式），或点击旁边的方块图标选择含 `extension.json` 的发布文件夹（开发便利入口，内容布局与包内一致）。安装或更新后需手动启用。只启用可信来源的扩展，详见[本地扩展开发与管理](docs/本地扩展.md)。
- 如果已启用的扩展导致界面无法启动，运行 `cargo run --locked -- --disable-extensions` 打开暂停加载扩展的窗口，然后禁用或卸载故障扩展。
- 从顶部命令框或 Ctrl+P 打开命令面板。macOS 使用 Command 作为主修饰键。
- 首次启动时空侧栏收起，左侧导航保留。点击图标打开左侧栏。右键导航可固定或取消固定图标，右键视图标题可单独隐藏视图。从「视图」菜单重新打开视图不会重新固定图标。导航栏可独立隐藏。
- 拖动视图标题可在左右侧栏和面板间移动。放到目标组中间合并为标签，放到上沿或下沿形成独立组。拖动分隔线调整尺寸，双击恢复默认值。右键标题也能调整位置。
- 拖动视图标题栏空白处可移动整组，拖动标签只移动该视图。多个标签组成的组也可以从标题菜单移到其他区域。组内暂时隐藏的标签随组移动。
- 栏宽不足时，视图标题放不下的操作会收入「更多」。设置页显示侧栏实际宽度，受限时同时标出偏好宽度。仅调整窗口大小会保留原偏好。
- 通知列表中的未读消息进入可见区域后才标为已读。被筛选隐藏的消息保留未读标记。
- 拖动页面标签可以排序或跨组移动。放到页面四周可分屏。空间不足时，先收起侧栏或面板再拆分。专注模式下暂停新增分屏。使用「页面」菜单可合并页面组或关闭包含待加载标签的组。
- 目标组已有相同页面时，移动操作会保留两份实例并提示。合并涉及重复页面时需确认，优先保留当前组的实例。拖动分隔线期间按 Esc 可以还原原尺寸。
- 「保存当前布局」包含页面分组、标签、停靠区和导航偏好。恢复会替换当前界面排列。「重置工作台布局」只重置停靠区和导航。
- 标签可用方向键、Home 和 End 切换。Esc 优先取消拖动或关闭当前弹层，再退出专注模式或收起浮动栏。保存失败时可点击状态栏重试。
- 从「工作台」菜单隐藏到托盘。默认关闭窗口会退出，可在设置中开启「关闭窗口时隐藏到托盘」。从托盘菜单可显示、隐藏或退出。托盘不可用时禁用隐藏操作。
- 正常退出会等待保存。保存失败时可以取消退出，期间已撤销的入口保持移除。若页面无法响应退出请求，系统会弹出确认框。强制退出可能丢失未保存的修改。等待时间可在 [workbench.json](resources/workbench.json) 的 `timing` 中调整。

## 代码边界

| 位置 | 职责 |
| --- | --- |
| `src/window.rs`、`src/chrome.rs`、`src/tray.rs`、`src/wake.rs`、`src/prompt.rs` | 原生事件循环、窗口操作、系统托盘、唤回与原生退出确认 |
| `src/host.rs`、`src/session.rs`、`src/storage.rs` | 启动、读取偏好、提交布局与偏好 |
| `src/packages.rs`、`ui/core/packages.js`、`ui/views/packages.js` | 本地扩展发现、安装、版本检查、启停、资源加载与管理界面 |
| `src/platform/` | 隔离操作系统相关的存储操作 |
| `ui/core/contributions.js` | 注册、挂载和撤销页面、视图、命令 |
| `src/runtime/`、`src/client.rs` | 当前数据目录的扩展管理进程、独立后台和窗口连接 |
| `src/manifest.rs`、`ui/shell.d.ts` | V2 清单校验、包和界面接口 |
| `ui/core/extensions.js`、`ui/core/surfaces.js` | 声明注册、受限界面与挂载生命周期 |
| `sdk/`、`src/bin/workbench-pack.rs` | Rust SDK、界面桥与离线打包 |
| `ui/model/` | 页面分组、停靠布局及其序列化 |
| `ui/views/` | 通用视图、页面容器和窗口交互 |
| `resources/`、`i18n/` | 图标、默认值、命令、菜单及中英文文案 |
| `sdk-ts/` | TypeScript 扩展后台 SDK；不进入工作台运行时 |
| `extensions/macro/` | 宏业务扩展与动作贡献包；独立构建、独立安装，不参与 `cargo build` |

### 接入扩展

扩展使用 V2 清单，按需要交付声明、静态界面和独立的原生后台。工作台与后台使用同一套双向协议。扩展不需要引用工作台内部代码。旧包保持原样，运行入口已移除。**工作台核心不包含宏或其他业务功能**；当前实际的业务实现是独立目录 `extensions/macro/` 下的 `rmt.macro` 与 `rmt.macro.basic` 扩展包，不随 `cargo build` 打包，需按扩展包安装启用。

[安装与开发](docs/本地扩展.md) · [通信协议](docs/扩展协议-v2.md) · [扩展平台完整方案](docs/扩展平台完整方案.md) · [架构方案](docs/扩展系统架构设计.md) · [历史记录归档](docs/archive/README.md) · [TypeScript 后台 SDK](sdk-ts/README.md) · [宏业务扩展](extensions/macro/README.md)

### TypeScript 扩展工具链

TypeScript 后台 SDK 与宏扩展使用根目录的 npm 工程构建，工作台 Rust 构建不依赖 Node。安装 Node.js 20+ 后：

```sh
npm install
npm run test          # TS 后端/UI SDK、宏扩展单测（会构建测试用扩展）
npm run release:macro # 构建并打包宏扩展
npm run verify        # 完整本地验证（含 Rust/Clippy、真实宏 E2E、平台一致性 E2E）
```

扩展分发的唯一正式格式是 `.rmtpkg`（确定性 ZIP 容器，根目录为 `extension.json`）；官方与第三方扩展共用 `workbench-pack`、安装界面、完整性校验和授权流程。`cargo test --locked --workspace` 包含该容器的往返、确定性与非法包测试。

平台层 SDK 与测试：

- [TypeScript 后台 SDK](sdk-ts/README.md)
- [TypeScript UI 草稿 SDK](sdk-ui/README.md)：`@rmt/workbench-ui`，把草稿接入 `api.snapshot(..., true)` 与关闭保存契约。
- [平台一致性测试夹具](conformance/fixture/README.md)：非产品扩展，仅用于真实宿主验证草稿/关闭保存/跨窗口广播等通用契约，并提供一个仅测试用的慢速动作（`npm run test:conformance:e2e`）。
- [性能基线](docs/性能基线.md)：空工作台 release 冷/热启动与进程树内存基线及测量脚本。
- [GitHub CI](.github/workflows/ci.yml) 运行单测、Clippy 与构建；真实窗口 E2E 在独立的自托管 Windows 工作流中手动触发。

自定义扩展界面支持 ES module 静态资源；界面在沙箱的不透明来源中运行，不能读取工作台 DOM 或直接调用宿主 IPC。宏工作区已接入草稿保护/关闭保存、修订冲突、多窗口广播、撤销重做与可取消任务；真实宿主验收（Windows）见 [宏业务扩展](extensions/macro/README.md#真实宿主端到端验证)。

## 数据

默认使用系统本地应用数据目录下的 `RMT/Workbench`，可用 `RMT_WORKBENCH_HOME` 指定独立目录。各窗口使用自己的 `layout.json` 和 `window.json`，偏好与快捷键共用 `preferences.json`。工作台不读取、迁移或清理旧版文件会话、用户文档和草稿。

读取和提交时，宿主根据 [settings.json](resources/settings.json) 校验内置偏好，允许省略字段并保留暂未加载的模块设置。确认损坏的记录会单独保留为 `.damaged` 文件。主记录损坏时优先恢复有效备份，备份损坏时用有效主记录重建。更高版本或无法读取的文件受保护。

若另一窗口已经修改偏好，先确认本窗口的未保存修改，再选择「重新加载设置」。宿主未能及时确认写入时，状态栏保留失败提示，重试会核对当前磁盘版本。

[模块接入与布局](docs/模块接入与布局.md) · [此前 P0 到 P5 记录](docs/archive/工作台完善-P0-P5.md)
