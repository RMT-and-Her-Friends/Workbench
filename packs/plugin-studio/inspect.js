export const idPattern=/^[a-z][a-z0-9_-]{0,62}$/
export const versionPattern=/^(?:0|[1-9][0-9]{0,7})(?:\.(?:0|[1-9][0-9]{0,7})){2}$/
export const modulePattern=/^[a-zA-Z0-9_-]{1,80}\.js$/
export const size=s=>new TextEncoder().encode(s).length
export const human=n=>n<1024?n+' B':(n/1024).toFixed(1)+' KiB'
export const pathList=files=>['plugin.json','main.js','layout.html','style.css'].filter(f=>Object.hasOwn(files,f)).concat(Object.keys(files).filter(f=>!['plugin.json','main.js','layout.html','style.css'].includes(f)).sort())
export function parse(files){
  try{
    const doc=JSON.parse(files['plugin.json'])
    const ext=doc?.extensions?.['local.rmt.workbench']
    return {doc,ext,front:ext?.frontend}
  }catch(e){return {error:e.message}}
}
export function inspect(files){
  const {doc,ext,front,error}=parse(files),errors=[],warnings=[]
  const bad=(message,file='plugin.json')=>errors.push({file,message})
  const warn=(message,file='plugin.json')=>warnings.push({file,message})
  const names=Object.keys(files)
  const bytes=Object.values(files).reduce((n,s)=>n+size(s),0)
  const result={doc,front,errors,warnings,bytes}
  if(bytes>262144||names.length>72)bad('助手只处理最多 72 个文件、总计 256 KiB 的项目。')
  if(error||!doc||typeof doc!=='object'){bad('清单 JSON 无法解析。'+(error||''));return result}
  if(typeof doc.name!=='string'||!idPattern.test(doc.name))bad('标识以小写字母起始，仅使用小写字母、数字、短横线和下划线，最多 63 个字符。')
  if(doc.name==='plugin-studio')bad('请不要使用开发助手本身的标识。')
  if(typeof doc.version!=='string'||!versionPattern.test(doc.version))bad('版本号应为三段数字，例如 1.0.0。')
  if(!doc.displayName)warn('建议填写 displayName 便于识别。')
  if(!front||front.api!==1){bad('需要 extensions["local.rmt.workbench"].frontend，且 api 为 1。');return result}
  if(ext.runtimeService||ext.workbench||front.window||doc.mcpServers||doc.hooks)bad('仅支持纯前端工作区、标题栏或对话框项目。')
  const validList=x=>Array.isArray(x)&&x.every(s=>typeof s==='string')&&new Set(x).size===x.length
  const perms=validList(front.permissions)?front.permissions:[]
  const slots=validList(front.views)?front.views:[]
  const modules=validList(front.modules)?front.modules:[]
  if(!validList(front.permissions)||!validList(front.views))bad('permissions 与 views 应为没有重复项的字符串数组。')
  if(front.modules!==undefined&&!validList(front.modules))bad('modules 应为没有重复项的文件名数组。')
  if(front.execution!==undefined)bad('请移除旧字段 frontend.execution。')
  if(front.layout){
    if(!perms.includes('workspace'))bad('工作区缺少 workspace 权限。')
    if(!front.workspace?.title)bad('请填写 frontend.workspace.title。')
    if(!files['layout.html']?.trim())bad('工作区缺少 layout.html 内容。','layout.html')
    else {
      const t=document.createElement('template')
      t.innerHTML=files['layout.html']
      for(const part of t.content.querySelectorAll('template[data-view]')){
        if(!slots.includes(part.dataset.view))bad('未在 views 中声明插槽 '+part.dataset.view,'layout.html')
      }
      if(/<script\b/i.test(files['layout.html']))warn('建议把脚本放入 main.js。','layout.html')
    }
    if(front.workspace?.theme||front.workspace?.setup)warn('预览不会执行自定义主题及布局初始化模块。')
  }else if(files['layout.html'])bad('使用 layout.html 需要声明 frontend.layout。')
  for(const name of modules)if(!modulePattern.test(name)||name==='main.js'||!Object.hasOwn(files,name))bad('额外模块声明无效或文件缺失：'+name)
  if(!/\bexport\s+(?:(?:async\s+)?function\s+activate\b|(?:const|let|var)\s+activate\b|\{[^}]*\bactivate\b)/.test(files['main.js']||''))bad('入口需要导出 activate(ctx) 函数。','main.js')
  const unique=new Set()
  for(const [name,text] of Object.entries(files)){
    if(unique.has(name.toLowerCase()))bad('文件名重复：'+name,name)
    unique.add(name.toLowerCase())
    if(['style.css','layout.html','plugin.json'].includes(name))continue
    if(!modulePattern.test(name)||name!=='main.js'&&!modules.includes(name))bad('请将脚本加入 frontend.modules：'+name,name)
    for(const [,src] of text.matchAll(/(?:\bfrom\s*|\bimport\s*(?:\(\s*)?)['"]([^'"]+)['"]/g)){
      if(src.startsWith('../../sdk/'))warn('预览不加载宿主模块 '+src+'，请在安装后验证。',name)
      else if(!src.startsWith('./')||!Object.hasOwn(files,src.slice(2)))bad('没有找到本地依赖 '+src,name)
    }
    if(/\bctx\.storage\b/.test(text)&&!perms.includes('storage'))warn('使用 ctx.storage 需要 storage 权限。',name)
    if(/\bctx\.tasks\.subscribe\b/.test(text)&&!perms.some(p=>['tasks.summary','tasks.read'].includes(p)))warn('订阅任务需要 tasks.summary 或 tasks.read。',name)
  }
  return result
}
