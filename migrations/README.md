# 旧版发行数据

这里记录过去已发布的路径、来源凭据和元数据格式。构建将这些静态数据归入宿主版本。安装包没有登记或修改本表的接口。新插件直接使用自己的数据目录、命名空间和服务契约。

| 文件 | 消费位置与限制 |
|---|---|
| [legacy-windows-bundle.json](legacy-windows-bundle.json) | 以 ef62b6a 的随附工具、界面和服务清单冻结旧 Windows 文件集合。仅供更新器恢复已中断、没有发行清单的旧作业，不能用于发起新升级。 |
| [profile-entries.json](profile-entries.json) | [旧目录导入](../src/data_home.rs)仅在默认目录不存在且旧目录没有完成标志时执行。整批暂存后发布，保留原件，遇到链接或复制错误即停止 |
| [default-trees.json](default-trees.json) | [安装器](../src/plugins/install.rs)用精确目录摘要识别 0.9.2 把默认包记为本地安装的历史副本。已有备份、内容变化或回执不符时，保留独立安装 |
| [workspace-storage.json](workspace-storage.json) | [界面迁入](../src/plugins/workspace_data/transfer.rs)核对安装、停用状态和存储权限，用户确认后只复制缺失项。旧值保留，完成后不重复导入 |
| [service-storage.json](service-storage.json) | [服务存储](../src/plugins/service_storage.rs)按已核实的发行来源定位历史文件。首次准备私有数据时只复制表内路径，校验后提交。服务只取得自身副本，不能追加导入范围 |
| [metadata-requirements.json](metadata-requirements.json) | [环境检查](../src/platform/requirements.rs)按操作系统识别旧清单中表示工具元数据格式的要求。它们不进入公开宿主能力列表 |
| [tool-metadata.json](tool-metadata.json) | [工具元数据导入](../src/plugins/tool_metadata.rs)把旧声明映射为命名空间数据，只允许缩小调用范围。服务各自解释内容 |

历史记录不能授予工具调用权、恢复旧进程输入或更改用户的启用选择。安装回执和工具授权账本各自验证，旧副本的哈希相等不代表用户已批准当前调用。
