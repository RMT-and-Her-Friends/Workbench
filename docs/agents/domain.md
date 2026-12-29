# Domain Docs

## 开始探索前

先读根目录 `GLOSSARY-MAP.md`，按任务读取相关领域的术语表、全局 `docs/adr/` 和领域内的架构决策记录。涉及跨领域契约时，同时读取提供方和消费方的文档。

## 多领域布局

| 领域 | 术语表 | 领域决策 |
| --- | --- | --- |
| 平台 | `docs/domain/platform/GLOSSARY.md` | `docs/domain/platform/adr/` |
| 宏 | `docs/domain/macro/GLOSSARY.md` | `docs/domain/macro/adr/` |
| AI 对话 | `docs/domain/ai/GLOSSARY.md` | `docs/domain/ai/adr/` |

宏编辑器和宏服务共用宏领域文档。聊天工作区和 AI 服务共用 AI 对话领域文档。跨领域决策放在根目录的 `docs/adr/`。

索引尚未创建时按上表查找。文件缺失时静默继续，不预建空文件。首次确定术语时由 `domain-modeling` 创建相应词汇表并更新根索引，首次记录决策时再创建对应的 ADR 目录。

## 使用规则

工单、设计、假设和测试名称沿用对应领域的术语。遇到同名异义词，注明所属领域。缺少术语时先核对已有用法，再把确实存在的空缺交给 `domain-modeling`。

提案与现有 ADR 冲突时，明确指出决策编号、冲突点和重新讨论的理由。
