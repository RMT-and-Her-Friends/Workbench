import {duplicate,flatten,inherited,renameReferences,type Library,type Item,type Settings} from './model.ts'
import {descendants,labels} from './content.ts'

const links=['onStart','onEnd','onStop'] as const
export const archive:Item={id:'@archive',name:'导入导出',kind:'folder',steps:[],parent:null}
export function scheme(doc:Library,selection:string[]){
  const selected=descendants(doc.items,selection.length?selection:doc.items.map(i=>i.id))
  const missing=new Set<string>()
  const items:Item[]=[]
  for(const id of selected){
    const source=doc.items.find(i=>i.id===id)
    if(!source){missing.add(id);continue}
    const it=structuredClone(source)
    delete it.pins
    if(!it.parent||!selected.has(it.parent)){
      it.parent=null
      for(const field of Object.keys(labels) as (keyof Settings)[]){
        const value=inherited(doc,source,field).value
        if(value!==undefined)Object.assign(it,{[field]:value})
      }
    }
    if(it.target||it.target===null)it.requiresTarget=true
    delete it.target
    for(const member of [...(it.wheel??[]),...(it.panel??[])])selected.add(member)
    for(const r of it.rules??[])for(const a of r.actions??[])if(a.target)selected.add(a.target)
    for(const k of links)if(it[k])selected.add(it[k])
    for(const step of flatten(it.steps??[])){
      if(step.target)step.target=null
      if(step.callee)selected.add(step.callee)
      if(['openFile','launchApp'].includes(step.kind))step.value=''
    }
    items.push(it)
  }
  const globals=structuredClone(doc.globals??[]).filter(v=>!selection.length||renameReferences({version:1,items,workspace:{tabs:[],active:null}},null,v,undefined,doc).length)
  return {document:{version:1,items,globals,workspace:{tabs:[],active:null}} as Library,missing:[...missing]}
}

function freeName(name:string,names:Set<string>){
  let next=name,n=2
  while(names.has(next))next=name+'_'+n++
  names.add(next)
  return next
}
export function mergeScheme(doc:Library,input:Library,enable:boolean){
  const source=structuredClone(input)
  const merged=structuredClone(doc)
  const names=new Set(doc.items.filter(i=>!i.parent).map(i=>i.name))
  const taken=new Set(doc.globals?.map(v=>v.name))
  const globals=new Set([...taken,...(source.globals??[]).map(v=>v.name)])
  const notes:string[]=[],missing:string[]=[]
  for(const variable of source.globals??[]){
    variable.id=crypto.randomUUID()
    if(taken.has(variable.name)){
      const replacement=freeName(variable.name,globals)
      renameReferences(source,null,variable,replacement)
      notes.push('全局变量 '+variable.name+' → '+replacement)
      variable.name=replacement
    }
    ;(merged.globals??=[]).push(variable)
  }
  const map=new Map(source.items.map(it=>[it.id,crypto.randomUUID()]))
  function remap(id:string){
    const value=map.get(id)
    if(value)return value
    missing.push(id)
    return 'missing-'+crypto.randomUUID()
  }
  const occupied=new Set(doc.items.flatMap(it=>[it.hotkey,...it.rules?.map(r=>r.button)??[]]).filter(Boolean))
  for(const it of source.items){
    if(doc.items.some(i=>i.id===it.id||i.origin===it.id))notes.push(it.name+' · 已有同来源内容')
    it.origin=it.origin??it.id
    it.id=remap(it.id)
    if(it.parent)it.parent=remap(it.parent)
    else{
      const next=freeName(it.name,names)
      if(next!==it.name)notes.push(it.name+' → '+next)
      it.name=next
    }
    if(it.requiresTarget||it.target)notes.push(it.name+' · 需重新绑定目标')
    if(it.requiresTarget||it.target!==undefined||!it.parent)it.target=null
    if(!it.parent)for(const key of links)it[key]??=''
    delete it.requiresTarget
    for(const k of ['wheel','panel'] as const)if(it[k])it[k]=it[k].map(remap)
    if(it.mapping)it.mapping.enabled=false
    if(it.kind==='macro'&&!enable)it.enabled=false
    for(const k of links)if(it[k])it[k]=remap(it[k])
    if(it.hotkey&&occupied.has(it.hotkey))notes.push(it.name+' · 按键占用 '+it.hotkey)
    for(const r of it.rules??[]){
      r.id=crypto.randomUUID()
      for(const a of r.actions??[])if(a.target)a.target=remap(a.target)
      if(r.kind==='device'&&r.button&&occupied.has(r.button))notes.push(it.name+' · 按键占用 '+r.button)
    }
    it.steps=duplicate(it.steps??[])
    for(const step of flatten(it.steps)){
      if(step.target!==undefined){
        step.target=null;it.enabled=false
        notes.push(it.name+' · 需重新绑定单步窗口，已停用')
      }
      if(step.callee)step.callee=remap(step.callee)
      if(['openFile','launchApp'].includes(step.kind)){
        step.value=''
        it.enabled=false
        notes.push(it.name+' · 需重新指定本机文件或程序，已停用')
      }
      if(['readClipboard','writeClipboard'].includes(step.kind))notes.push(it.name+' · 会访问剪贴板')
    }
    merged.items.push(it)
  }
  return {merged,notes,missing}
}
