# Workbench UI 草稿 SDK

`@rmt/workbench-ui` 提供界面扩展常用的类型和草稿绑定，不包含任何业务逻辑。它建立在公开的 `window.workbench` 界面桥上，不读取宿主 DOM 或内部对象。

## 草稿/保存/关闭契约

工作台只认识两件事：

1. 界面通过 `api.snapshot(data, true)` 报告未保存草稿。`data` 默认每份不超过 32 KiB（快照配额见 [workbench.json](../resources/workbench.json)）。
2. 用户选择“保存”关闭时，工作台把同一份 `data` 交给该视图后台的 `surface.save` 方法；只有后台成功返回才关闭并清除 dirty。

因此编辑型扩展需要两部分配合：

- **界面**：使用 `createDraftSession()`，在每次编辑时调用 `update()`，显式保存成功后调用 `markSaved(savedValue)`，丢弃或重新加载时调用 `reset(savedValue)`。
- **后台**：实现 `surface.save`，校验 `params.data`（`{ v: 1, draft: ... }`），走与显式保存命令相同的持久化、修订号和冲突检查逻辑；失败要抛稳定错误码，不能吞错。

```ts
import { createDraftSession, readDraftSnapshot } from '@rmt/workbench-ui'

const drafts = createDraftSession(api, {
  create: () => ({ name: '', steps: [] as string[] }),
  restore: state => readDraftSnapshot(state, value => value as { name: string; steps: string[] }),
  encode: draft => ({ name: draft.name, steps: draft.steps }),
})

// 每次编辑后立即同步 dirty：
await drafts.update(current => ({ ...current, name: nextName }))

// 显式保存命令成功返回权威值后：
await drafts.markSaved(savedValue)

// 用户撤销修改或重新加载时：
await drafts.reset(savedValue)
```

`update()` 会立即调用 `api.snapshot(payload, true)`。不要等防抖计时器再报告 dirty，否则用户输入后立刻关闭窗口时，工作台可能还认为页面是干净的。快照写入失败（如超过配额）会从 `update` / `markSaved` / `reset` 返回的 Promise 抛出，界面必须提示且不能假装保存成功。

## 架构约束

- `DraftSession` 不调用业务保存命令。显式保存仍由界面调用自己的命令或桥 API，成功后调用 `markSaved`。
- 关闭时由工作台直接调用后台 `surface.save`，不会先经过界面；因此后台必须自己完成服务端验证和持久化。
- 多窗口冲突、修订号、服务状态广播属于扩展后台/领域模型职责。宿主提供 `ctx.broadcast(data, view?)` 以向本扩展所有已挂载界面推送更新；是否覆盖草稿由界面的冲突流程决定。
- 草稿只保存可恢复的小型数据，不保存密钥、大文件或完整业务数据库；业务数据保存在扩展后台的私有存储中。

## 构建与测试

```sh
npm run build:ui
npm run test:ui
```

该包目前提供草稿绑定；React/Vue 适配与更完整的 UI 工具属于后续阶段。
