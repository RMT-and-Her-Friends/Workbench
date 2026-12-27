import {h} from '../dom.js'
import {request} from '../protocol.js'
import {detail,notify} from '../ai/controls.js'
import {contributions,sameDefinition,stepTitle,describe} from './steps.js'
import {walkSteps} from './action-links.js'
import {exportPackage,importPackage} from './package-graph.js'
import {inspectPackage,packImages,checkImages,unpackImages} from './package-resources.js'

function section(title,rows,open=false){
  const list=h('div','ma-selection')
  for(const row of rows)list.append(typeof row==='string'?h('div','',h('bdi','',row)):row)
  const part=h('details','mp-section',h('summary','',title),list)
  part.open=open
  return part
}
function contents(items,info){
  const byId=new Map(items.map(i=>[i.id,i]))
  function label(item){
    const path=[]
    for(let p=item;p;p=byId.get(p.parent))path.unshift(p.name)
    return path.join(' / ')
  }
  const targets=new Map(items.filter(i=>i.kind==='macro').map(i=>[i.id,label(i)]))
  const rows=items.map(item=>{
    if(item.kind==='folder')return h('div','mp-folder',h('bdi','',label(item)),h('small','','文件夹'))
    const head=h('summary','',h('bdi','',label(item)),h('small','',item.steps.length+' 步'+(item.action?' · 自定义动作':'')))
    const view=h('details','mp-steps',head)
    view.ontoggle=()=>{
      if(!view.open||view.children.length>1)return
      walkSteps(item.steps,(n,order,inactive)=>{
        const line=[order,stepTitle(n),describe(n,targets)].filter(Boolean).join(' · ')
        view.append(h('p',inactive?'ma-disabled':'',(inactive?'已禁用 · ':'')+line))
      })
    }
    return view
  })
  const count=targets.size+' 个宏 · '+(items.length-targets.size)+' 个文件夹 · '+info.steps+' 步'
  const panel=section(count,rows,true)
  panel.dataset.role='package-contents'
  return panel
}

function overview(items,info){
  const panel=h('div','mp-package',contents(items,info))
  const tools=info.dependencies
  if(tools.length){
    const issues=tools.filter(t=>t.issue).length
    const summary='所需工具 · '+tools.length+' 项'+(issues?'，'+issues+' 项需核对':'')
    panel.append(section(summary,tools.map(t=>h('div',t.issue?'ma-warning':'',
      h('bdi','',t.plugin+' / '+t.server+' / '+t.name),t.issue?h('strong','',t.issue):null)),!!issues))
  }
  if(info.triggers)panel.append(h('p','',info.triggers+' 条触发器配置均以关闭状态保留。'))
  if(info.dynamic)panel.append(h('p','ma-warning',info.dynamic+' 处图片由运行参数或变量提供，请另外准备。'))
  return panel
}

export function packageTools({items,uuid,preview,sharedNames,snapshot,appendPackage}){
  async function share(item){
    try{
      const revision=await snapshot()
      const data=exportPackage({items:items(),root:item?.id??null})
      const tools=contributions()
      const info=inspectPackage(data.items,tools,sameDefinition)
      const panel=overview(data.items,info)
      const boxes=[]
      if(info.images.size){
        const count=h('summary')
        const list=h('div','ma-selection')
        function update(){
          count.textContent='随包附带图片 · 已选 '+boxes.filter(b=>b.checked).length+' / '+boxes.length
        }
        for(const [path,refs] of info.images){
          const check=h('input')
          check.type='checkbox'
          check.dataset.role='package-image'
          check.onchange=update
          boxes.push(check)
          list.append(h('label','',check,h('bdi','',path),h('small','',refs.length+' 处')))
        }
        const images=h('details','mp-section',count,
          h('p','','仅在导出时读取勾选的本机 PNG 或 JPEG。未勾选的图片保留原路径。'),list)
        images.open=true
        update()
        panel.append(images)
      }
      preview('导出宏包 · '+data.name,'导出',async()=>{
        const paths=[...info.images.keys()].filter((_,i)=>boxes[i].checked)
        const {path}=await request('macro.exportPackage',{...packImages(data,tools,paths),revision})
        return path
      },panel,h('p','','包含引用的子宏、参数、备注和预设。分享前请检查路径、图片和敏感内容。共享变量的当前值、插件和授权不随包导出。'))
    }catch(error){notify(error.detail||error.message||detail(error))}
  }

  async function open(data){
    const revision=await snapshot()
    const shared=await sharedNames()
    const plan=importPackage({data,items:items(),uuid,shared})
    const tools=contributions()
    const info=inspectPackage(plan.items,tools,sameDefinition)
    const resources=data.resources===undefined?[]:data.resources
    const external=checkImages(info.images,resources)
    const panel=overview(plan.items,info)
    if(resources.length)panel.append(h('p','',resources.length+' 张图片将在确认时校验，另存到新的宏资源目录并更新引用。'))
    if(external.length)panel.append(section('未附带图片 · '+external.length+' 个原路径需核对',external,true))
    if(plan.renames.length){
      const changes=plan.renames.map(({kind,from,to})=>({shared:'共享变量',macro:'宏',folder:'文件夹'})[kind]+' · '+from+' → '+to)
      panel.append(section('重名处理 · 仅修改导入内容',changes,true))
    }
    preview('导入宏包 · '+data.name,'导入',()=>appendPackage(plan,revision,async()=>{
      if(!resources.length)return {items:plan.items}
      const {ticket,paths}=await request('macro.prepareImages',{resources})
      return {ticket,items:unpackImages(plan.items,tools,resources,paths)}
    }),panel,h('p','','只添加新项目，不覆盖现有宏。不会自动运行、安装插件或导入授权。请在运行前检查步骤和本机路径。'))
  }
  return {open,exportPackage:share}
}
