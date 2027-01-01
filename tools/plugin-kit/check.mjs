import {lstatSync,readFileSync} from 'node:fs'
import {spawnSync} from 'node:child_process'
import {fileURLToPath} from 'node:url'
import path from 'node:path'
import {actionDetails} from './actions.mjs'
import {contracts} from './contracts.mjs'
import {idPattern,modulePattern,versionPattern} from './inspect.mjs'

const object=x=>x!==null&&typeof x==='object'&&!Array.isArray(x)
const text=x=>typeof x==='string'&&x.trim().length>0
const id=x=>text(x)&&/^[\w.-]+$/.test(x)
const tool=x=>text(x)&&/^[\w-]{1,64}$/.test(x)
const pluginRoot='${PLUGIN_ROOT}/'
const permissions=new Set(('tasks.read tasks.own tasks.service tasks.render tasks.indicator tasks.summary tasks.control tasks.handover windows.overlay configuration storage workspace tools.catalog skills.catalog skills.discover skills.read skills.manual skills.automatic tools.manage clipboard.write tasks.provide process.run').split(' '))

function requireField(ok,field,hint){
  if(!ok)throw Error('plugin.json '+field+' · '+hint)
}
function entries(value,field){
  requireField(object(value),field,'请填写对象')
  return Object.entries(value)
}
function list(value,field,valid=id){
  requireField(Array.isArray(value),field,'请填写数组')
  const seen=new Set()
  for(const [i,item] of value.entries()){
    const key=object(item)?item.id??item.name:item
    requireField(valid(item)&&!seen.has(key),field+'['+i+']','请核对条目格式和重复标识')
    seen.add(key)
  }
  return value
}
function versions(value,field){
  for(const [name,v] of entries(value,field))
    requireField(id(name)&&Number.isSafeInteger(v)&&v>0,field+'.'+name,'请指定有效服务名和正整数主版本')
}

function link(scripts,entry){
  const helper=fileURLToPath(new URL('./link.mjs',import.meta.url))
  const result=spawnSync(process.execPath,['--experimental-vm-modules','--no-warnings',helper,entry],
    {input:JSON.stringify(scripts),windowsHide:true,encoding:'utf8'})
  if(result.status!==0)throw Error(entry+' 请检查 activate(ctx) 导出与模块导入 · '+(result.stderr||result.error))
}

export function check(root){
  const files=new Map()
  try{return inspect(root,files)}
  catch(error){
    // Preserve only the bytes already checked. Never re-read a changed project
    // to identify a failed attempt.
    error.snapshot=files
    throw error
  }
}

function inspect(root,files){
  function entry(file,field){
    if(!text(file)||!/^(?:[\w-]+\/)*[\w-]+(?:\.[\w-]+)*$/.test(file))
      throw Error(field+' 请填写包内相对路径')
    let dir=root
    for(const part of file.split('/').slice(0,-1)){
      dir=path.join(dir,part)
      if(!lstatSync(dir,{throwIfNoEntry:false})?.isDirectory())throw Error(field+' 请检查目录 '+part)
    }
    if(!lstatSync(path.join(root,file),{throwIfNoEntry:false})?.isFile())throw Error(field+' 缺少 '+file)
  }
  function read(file,field){
    const full=path.join(root,file)
    const stat=lstatSync(full,{throwIfNoEntry:false})
    if(!stat?.isFile()||stat.nlink!==1||stat.size>1048576)
      throw Error(field+' 缺少或无法读取 '+file+'，请提供 1 MiB 以内的普通文件')
    const data=readFileSync(full)
    files.set(file,data)
    try{return new TextDecoder('utf-8',{fatal:true}).decode(data)}
    catch{throw Error(file+' 请使用 UTF-8')}
  }
  function sdkFiles(scripts,modules){
    for(const name of ['main.mjs',...modules])scripts[name]=read(name,'SDK')
    read('LICENSE','SDK')
    link(scripts,'main.mjs')
  }
  function json(file){
    const source=read(file,'项目')
    try{return JSON.parse(source)}
    catch{throw Error(file+' JSON 格式错误，请检查引号与逗号')}
  }
  const doc=json('plugin.json')
  requireField(doc?.$schema==='https://agent-plugins.org/schemas/1.1.0/plugin.schema.json','$schema','请使用模板中的 Agent Plugins 1.1.0 地址')
  requireField(text(doc.name)&&idPattern.test(doc.name),'name','请用小写字母开头，仅用小写字母、数字、短横线或下划线，最多 63 字符')
  requireField(text(doc.displayName),'displayName','请填写显示标题')
  requireField(text(doc.version)&&versionPattern.test(doc.version),'version','请填写三段版本号，如 1.0.0')
  const ext=doc.extensions?.['local.rmt.workbench']
  requireField(object(ext),'extensions["local.rmt.workbench"]','请从模板复制扩展结构')
  const {frontend:f,runtimeService:service}=ext
  const report={name:doc.name,version:doc.version,displayName:doc.displayName,requires:ext.requires,
    commands:[],menus:[],workspace:null,services:{},tools:[],macroActions:[]}
  if(ext.requires!==undefined){
    entries(ext.requires,'requires')
    if(ext.requires.runtime!==undefined){
      const runtime=ext.requires.runtime
      requireField(object(runtime)&&Object.keys(runtime).length===1&&text(runtime.node),
        'requires.runtime','请仅列出 node 版本范围，例如 >=22')
      report.runtime='Node.js '+runtime.node+' · 缺失时依赖它的脚本服务和工具无法启动，安装时由宿主核对版本'
    }
    if(ext.requires.capabilities!==undefined)list(ext.requires.capabilities,'requires.capabilities')
  }
  if(f!==undefined){
    requireField(f?.api===1,'frontend.api','请填写 1')
    requireField(f.execution===undefined,'frontend.execution','请移除旧字段')
    report.permissions=list(f.permissions,'frontend.permissions',p=>permissions.has(p))
    report.views=list(f.views===undefined?[]:f.views,'frontend.views')
    if(f.commands!==undefined)report.commands=list(f.commands,'frontend.commands',c=>id(c?.id)).map(c=>c.id)
    if(f.menus!==undefined)report.menus=list(f.menus,'frontend.menus')
    for(const key of ['provides','requiresServices','uses']){
      if(f[key]!==undefined)versions(f[key],'frontend.'+key)
    }
    report.services.frontend=f.provides
    report.requiresServices=f.requiresServices
    report.uses=f.uses
    if(f.layout!==undefined)requireField(typeof f.layout==='boolean','frontend.layout','请填写布尔值')
    const modules=list(f.modules===undefined?[]:f.modules,'frontend.modules',
      name=>text(name)&&modulePattern.test(name)&&name.toLowerCase()!=='main.js')
    requireField(new Set(modules.map(s=>s.toLowerCase())).size===modules.length,'frontend.modules','文件名不能仅大小写不同')
    if(f.layout||f.workspace!==undefined){
      requireField(f.layout===true&&report.permissions.includes('workspace'),'frontend.layout / frontend.permissions','工作区需要 layout 和 workspace 权限')
      requireField(text(f.workspace?.title),'frontend.workspace.title','请填写工作区标题')
      report.workspace=f.workspace.title
      for(const key of ['theme','setup'])if(f.workspace[key]!==undefined)
        requireField(modules.includes(f.workspace[key]),'frontend.workspace.'+key,'请在 frontend.modules 中声明模块')
      const html=read('layout.html','frontend.layout')
      for(const [,slot] of html.matchAll(/<template\b[^>]*\bdata-view=["']([^"']+)["']/gi))
        requireField(report.views.includes(slot),'frontend.views','请声明 layout.html 插槽 '+slot)
      if(lstatSync(path.join(root,'style.css'),{throwIfNoEntry:false}))read('style.css','frontend.layout')
    }
    if(f.window!==undefined)read('window.html','frontend.window')
    const scripts={'main.js':read('main.js','frontend')}
    for(const name of modules)scripts[name]=read(name,'frontend.modules')
    if(Object.values(scripts).some(s=>/\bctx\.tasks\.subscribe\b/.test(s)))
      requireField(report.permissions.some(p=>['tasks.summary','tasks.read'].includes(p)),'frontend.permissions','订阅任务请声明 tasks.summary 或 tasks.read')
    link(scripts,'main.js')
    requireField([...files].reduce((n,[key,data])=>n+(key==='plugin.json'?0:data.length),0)<=4194304,'frontend','界面资源合计上限 4 MiB')
  }
  if(service!==undefined){
    requireField(service?.api===1,'runtimeService.api','请填写 1')
    versions(service.provides,'runtimeService.provides')
    requireField(Object.keys(service.provides).length,'runtimeService.provides','请声明服务')
    report.services.runtime=service.provides
    const key=service.script!==undefined?'script':'executable'
    requireField(!(service.script!==undefined&&service.executable!==undefined),'runtimeService','只保留一种服务入口')
    if(key==='script')requireField(service.script==='server.mjs','runtimeService.script','服务脚本入口须为 server.mjs')
    entry(service[key],'plugin.json runtimeService.'+key)
  }
  report.contracts=contracts(ext)
  if(ext.contributes!==undefined)entries(ext.contributes,'contributes')
  if(ext.contributes?.tools!==undefined){
    report.tools=list(ext.contributes.tools,'contributes.tools',t=>tool(t?.name)&&t.inputSchema?.type==='object').map(t=>t.name)
  }
  const field='toolMetadata.local.rmt.actions.v1'
  if(ext.toolMetadata!==undefined)entries(ext.toolMetadata,'toolMetadata')
  const actions=ext.toolMetadata?.['local.rmt.actions.v1']
  let toolPack=false
  const hasMcp=lstatSync(path.join(root,'mcp.json'),{throwIfNoEntry:false})
  if(report.tools.length||actions!==undefined||hasMcp){
    const mcp=json('mcp.json')
    if(mcp?.$schema!=='https://agent-plugins.org/schemas/1.1.0/mcp.schema.json'||Object.keys(mcp).length!==2)
      throw Error('mcp.json 请仅保留 1.1.0 的 $schema 与 mcpServers')
    const servers=mcp.mcpServers
    if(!object(servers)||!Object.keys(servers).length)throw Error('mcp.json 请声明 mcpServers 服务入口')
    for(const [name,s] of Object.entries(servers)){
      if(s?.type!=='stdio')throw Error('mcp.json mcpServers.'+name+'.type 请填写 stdio')
      if(!tool(name)||!text(s?.command))throw Error('mcp.json mcpServers.'+name+'.command 缺少入口')
      if(s.args!==undefined&&(!Array.isArray(s.args)||!s.args.every(text)))
        throw Error('mcp.json mcpServers.'+name+'.args 请填写字符串数组')
      for(const arg of [s.command,...(s.args??[])])
        if(arg.startsWith(pluginRoot))entry(arg.slice(pluginRoot.length),'mcp.json mcpServers.'+name)
    }
    if(!report.tools.length)report.discovery='工具待运行时核对'
    // Opt in only via the SDK launcher. Existing MCP projects can still be
    // inspected, but their command arguments never define the ZIP file list.
    const local=servers.local
    if(!f&&!service&&!ext.workbench&&!doc.hooks&&!doc.mcpServers&&
      report.tools.length&&Object.keys(servers).length===1&&
      local?.command==='node'&&local.args?.length===1&&local.args[0]===pluginRoot+'rmt-tool.mjs'&&
      Object.keys(local).every(k=>['type','command','args'].includes(k))){
      requireField(report.runtime,'requires.runtime.node','请声明 Node.js 版本范围')
      sdkFiles({'rmt-tool.mjs':read('rmt-tool.mjs','工具 SDK')},['plugin.mjs','tasks.mjs'])
      for(const [key,view] of entries(ext.views??{},'views')){
        requireField(Array.isArray(view?.blocks),'views.'+key+'.blocks','请填写视图内容')
        for(const block of view.blocks){
          if(block?.type==='tool')
            requireField(report.tools.some(name=>block.tool==='local/'+name),'views.'+key+'.blocks','请引用已声明的 local/工具名')
        }
      }
      if(ext.toolAudiences!==undefined)for(const [key,scope] of entries(ext.toolAudiences,'toolAudiences')){
        requireField(report.tools.some(name=>key==='local/'+name),'toolAudiences.'+key,'请引用已声明的 local/工具名')
        list(scope,'toolAudiences.'+key,s=>['interactive','automation','recording','monitor','view'].includes(s))
      }
      toolPack=true
    }
    if(actions!==undefined)requireField(ext.requires?.capabilities?.includes('mcp.metadata.v1'),
      'requires.capabilities','宏动作需要 mcp.metadata.v1')
    if(actions!==undefined)for(const [key,action] of entries(actions,field)){
      const [server,name,...rest]=key.split('/')
      requireField(!rest.length&&Object.hasOwn(servers,server)&&tool(name)&&(!report.tools.length||report.tools.includes(name)),
        field+'.'+key,'请引用已声明的 服务键/工具名')
      requireField(object(action)&&typeof action.macro==='boolean',field+'.'+key+'.macro','请填写布尔值')
      if(action.macro){
        if(toolPack&&action.actionContract!==undefined)actionDetails(ext,key,action)
        report.macroActions.push(key)
      }
    }
  }
  requireField(f||service||hasMcp,'frontend / runtimeService / mcp.json','缺少插件入口')
  // Custom services also use server.mjs. Only the supplied launcher opts in
  // to the fixed SDK file list, even when a custom service happens to own main.mjs.
  const server=!f&&!hasMcp&&!ext.workbench&&!doc.hooks&&!doc.mcpServers&&
    service?.script==='server.mjs'&&!service.channels&&Object.keys(service.provides).length===1
      ?read('server.mjs','服务入口'):undefined
  const servicePack=server!==undefined&&server.replaceAll('\r\n','\n')===
    readFileSync(new URL('./examples/service-provider/server.mjs',import.meta.url),'utf8').replaceAll('\r\n','\n')
  if(servicePack){
    requireField(report.runtime,'requires.runtime.node','请声明 Node.js 版本范围')
    requireField(report.contracts.provides.length===1,'runtimeService.contract','请声明发布者、标识和操作')
    requireField(ext.requires.capabilities.includes('services.registration.v1'),
      'requires.capabilities','请声明 services.registration.v1')
    sdkFiles({'server.mjs':server},['service.mjs'])
  }
  return {report,files,toolPack,servicePack,uiOnly:!!f&&!service&&!hasMcp&&!ext.workbench&&!doc.hooks&&!doc.mcpServers}
}
