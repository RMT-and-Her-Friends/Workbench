export const topics=[
 ['项目入口','插件最小结构','plugin.json 和 main.js 放在 ZIP 根目录。主入口导出 activate(ctx)，在 5 秒内完成激活。退出时用 ctx.onDispose 释放计时器或其他资源。','export function activate(ctx) {\n  ctx.notify("已启动 " + ctx.id)\n  ctx.onDispose(() => {})\n}'],
 ['工作区','独立页面与事件','清单的 frontend.api 为 1，layout 为 true。permissions 包含 workspace，views 声明 content。layout.html 放置 template[data-view="content"]。','const button = document.querySelector("button")\nctx.workspace.listen(button, "click", () => {\n  ctx.notify("你好")\n})'],
 ['本地数据','读取与保存草稿','声明 storage 权限。数据按插件标识隔离，使用可序列化的 JSON，不要存放密钥。预览数据仅保留至下次预览。','const note = ctx.storage.get("note") ?? ""\nctx.storage.set("note", note)\nctx.storage.delete("note")'],
 ['模块','拆分脚本','新增同级 .js 文件时，开发助手自动维护 frontend.modules。使用相对路径，浏览器扩展、网络脚本和外部软件包不在本工具支持范围内。','// helpers.js\nexport const double = n => n * 2\n\n// main.js\nimport {double} from ' + '"./helpers.js"'],
 ['标题栏','投影按钮','在 views 中声明 titlebar。普通界面插件通过 ctx.views 创建受支持的控件，无法访问宿主页面。','const button = ctx.views.h("button")\nbutton.textContent = "查看"\nbutton.onclick = () => ctx.notify("已点击")\nctx.views.mount("titlebar", button)'],
 ['服务发现','按版本调用服务','依赖可以声明在 frontend.requiresServices 或 uses。调用权限单独写入 frontend.servicePermissions。服务停用后重新发现。示例使用假设的 timer 服务。','const timer = await ctx.services.discover("timer", 1)\nif (timer) await timer.call("start", {seconds: 30})'],
 ['AI 生成','生成任意文本或结构化草稿','AI 服务 1.5.0 起支持。声明 frontend.uses.ai 为 1，frontend.servicePermissions.ai 为 ["model.assistance"]。由用户发起并核对模型及内容，在插件里校验返回的文本。取消时调用 ai.call("cancelComplete", {id})。预览不接入真实模型。','const ai = await ctx.services.discover("ai", 1)\nif (!ai) return ctx.notify("请先启用 AI 服务")\nconst {base, model} = await ai.call("assistance", {})\nif (!model) return ctx.notify("请先配置模型")\nconst id = crypto.randomUUID()\nconst prompt = "给我三个专注练习建议"\nconst {text} = await ai.call("complete",\n  {id, base, model, prompt}, {timeout:615000})\noutput.textContent = text'],
 ['统一任务','订阅任务状态','声明 tasks.v1 能力和 tasks.summary 权限。tasks.read 可查看历史与结果。停止等操作另需 tasks.control，且必须由执行器支持。','ctx.tasks.subscribe(({active}) => {\n  console.log("运行中", active.length)\n})'],
 ['命令事件','监听和回收','在 frontend.commands 中声明命令，在 listens 中声明外部事件。自定义事件名以插件标识加点开头。','ctx.events.on("services.changed", () => {\n  console.log("服务列表已变化")\n})'],
 ['安装升级','从本地安装 ZIP','在插件中心选择导出的 ZIP，确认内容再启用。更新时保留标识，先递增版本。安装前请核对权限，已启用的旧版需要先停用。插件停用不等于删除草稿。','1.0.0  →  1.0.1'],
 ['预览边界','隔离的模拟环境','新模板自动预览，导入项目需手动运行。预览提供独立页面、内存存储、简单控件和模拟任务，不连接真实模型、宿主服务或本机工具。请只运行可信代码。控制台显示预览内输出，安装后仍要验证真实权限与服务。','Ctrl + S       保存草稿\nCtrl + Enter   运行预览\nCtrl + F       文件内查找']
]
