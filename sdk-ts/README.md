# Workbench TypeScript 后台 SDK

`@rmt/workbench-sdk` 让扩展后台用 TypeScript/JavaScript 实现 Workbench 扩展协议 v2，而无需引用 Rust SDK 或工作台内部代码。界面桥仍是独立的 [sdk/workbench.js](../sdk/workbench.js) 与 [ui/shell.d.ts](../ui/shell.d.ts)；编辑型界面可使用配套的草稿 SDK [@rmt/workbench-ui](../sdk-ui/README.md)。

## 最小后台

```ts
import process from 'node:process'
import { Extension, RpcError } from '@rmt/workbench-sdk'

const extension = new Extension()
  .command('author.panel.refresh', async (ctx, params) => {
    const saved = await ctx.get('state') // 需要清单声明并在启用时授权 storage.private
    return { saved, input: params.args }
  })
  .service('author.panel.query', async (_ctx, params) => ({ items: [] }))

extension.run().catch(error => {
  console.error(error) // 只能写 stderr；stdout 专用于协议帧
  process.exitCode = 1
})
```

对应的 `extension.json` 仍需声明 `runtime.entries`、`commands`、`provides` 等字段，格式见[本地扩展开发与使用](../docs/本地扩展.md)与 [协议 v2](../docs/扩展协议-v2.md)。命令处理器的完整 ID 是 `command.execute/<id>`，SDK 的 `.command(id, handler)` 会完成这个映射。

## 处理函数与上下文

- `new Extension().on(method, handler)`：监听确切方法或带前缀的方法名；`command(id, handler)`、`service(id, handler)` 是便捷封装。
- 处理器签名为 `(ctx, params) => value | Promise<value>`，可并发执行；`params.args` 是界面/其他扩展传入的参数，`params.caller` 是调用方包 ID。
- `ctx.call(method, params)`：原始宿主调用。调用 `command.execute` / `service.*` 时会自动携带流令牌 `_context`，调用 `task.*` 时会自动携带 `operationId`，无需手动拼接。
- 封装：`ctx.get/set/remove`（私有存储，需要 `storage.private` 授权）、`ctx.points(point)`、`ctx.service/subscribe/unsubscribe/publish`、`ctx.acceptTask/progress/finish`（`finish(taskId, data, outcome?)` 的 `outcome` 可为 `completed`、`failed` 或 `cancelled`）、`ctx.update(surface, data)`、`ctx.broadcast(data, view?)`（向本扩展所有已挂载界面推送更新，可按视图过滤）、`ctx.setting`、`ctx.platform`。
- 取消：宿主发来 `$/cancelRequest` 时，SDK 会中止对应请求的 `ctx.signal`；长任务处理器应监听它，或检查 `ctx.cancelled`。
- 错误：`throw new RpcError('invalid')` 等使用稳定错误码；未识别的异常统一返回 `extensionError`，堆栈只写 stderr。预期业务错误也可以像宏引擎一样作为结果对象返回，避免丢失业务信息。
- 并发上限取自主机 `initialize.queue`。超出的请求返回 `stateBusy`；后台调用宿主使用 `initialize.timeout` 的超时时间。

## 传输与运行环境

后台通过 stdin/stdout 收发 **4 字节小端无符号长度 + UTF-8 JSON-RPC 2.0** 帧。SDK 自动完成 `initialize → ready → activate` 握手、请求/响应关联、取消、`deactivate` 与 stdin 关闭清理。不要把日志写到 stdout。

开发与测试使用 Node.js 20+；发布时不要求用户安装 Node。仓库的构建脚本先用 esbuild 打成单文件 ESM，再用固定版本的 [Lexe 0.1.19](https://www.npmjs.com/package/lexe) 编译成自包含可执行文件（当前 Windows x64 约 20 MiB）。Lexe 仅在构建阶段使用，生成的后台不依赖 Node 或工作台 SDK 文件；升级 Lexe 前请先运行 SDK 与扩展测试。

```sh
npm install
npm run build:sdk
npm run test:sdk
```

## 边界

该 SDK 只封装协议和运行生命周期，不提供 VS Code 式 API、包管理市场或安全沙箱。原生扩展以当前用户权限运行；`permissions` 只限制工作台提供的接口。目前以 Windows x86_64 为交付目标，其他平台需要补对应 Lexe 产物和宿主的实机验收。
