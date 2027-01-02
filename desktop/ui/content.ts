import {close,duplicate,flatten,inherited,type Library,type Item,type Settings} from './model.ts'

export const manager:Item={id:'@triggers',name:'触发管理',parent:null,kind:'folder',steps:[]}
export const root:Item={id:'@library',name:'我的内容',parent:null,kind:'folder',steps:[]}
export function descendants(items:Item[],ids:string[]){
  const all=new Set(ids)
  for(let size=-1;size!==all.size;){
    size=all.size
    for(const it of items)if(it.parent&&all.has(it.parent))all.add(it.id)
  }
  return all
}
const hooks=['onStart','onEnd','onStop'] as const
export const labels:Record<keyof Settings,string>={spread:'坐标浮动',retries:'匹配重试次数',retryDelay:'重试间隔',target:'目标窗口',delay:'启动延迟',interval:'重复间隔',times:'次数',limit:'最长时间',restart:'重复启动',focus:'失焦策略',jitter:'时间浮动',onStart:'开始前',onEnd:'结束后',onStop:'终止后'}
export function changes(doc:Library,ids:string[],to:string|null){
  const all=descendants(doc.items,ids)
  const next={...doc,items:doc.items.map(i=>ids.includes(i.id)?{...i,parent:to}:i)}
  return next.items.flatMap((it,index)=>{
    if(!all.has(it.id))return []
    return (Object.keys(labels) as (keyof Settings)[]).flatMap(k=>{
      const before=inherited(doc,doc.items[index],k),after=inherited(next,it,k)
      return JSON.stringify(before.value)===JSON.stringify(after.value)?[]:[it.name+' · '+labels[k]+'　'+before.source+' → '+after.source]
    })
  })
}
export function references(items:Item[],ids:Set<string>){
  return items.filter(it=>!ids.has(it.id)&&([...(it.wheel??[]),...(it.panel??[])].some(k=>ids.has(k))||it.rules?.some(r=>r.actions?.some(a=>a.target&&ids.has(a.target)))||hooks.some(k=>ids.has(it[k]??''))||flatten(it.steps??[]).some(s=>ids.has(s.callee??''))))
}
function unique(items:Item[],parent:string|null,name:string){
  let next=name,n=1
  while(items.some(it=>it.parent===parent&&it.name===next))next=name+' ('+(++n)+')'
  return next
}
export function copyItems(doc:Library,ids:string[],to:string|null){
  const all=descendants(doc.items,ids)
  const map=new Map([...all].map(id=>[id,crypto.randomUUID()]))
  const copies=structuredClone(doc.items.filter(i=>all.has(i.id)))
  for(const it of copies){
    const top=ids.includes(it.id)
    it.id=map.get(it.id)!
    it.parent=top?to:map.get(it.parent!)!
    if(top)it.name=unique(doc.items,to,it.name)
    for(const k of ['wheel','panel'] as const)if(it[k])it[k]=it[k].map(id=>map.get(id)??id)
    for(const r of it.rules??[]){
      r.id=crypto.randomUUID()
      for(const a of r.actions??[])if(a.target)a.target=map.get(a.target)??a.target
    }
    it.steps=duplicate(it.steps??[])
    for(const s of flatten(it.steps))if(s.callee)s.callee=map.get(s.callee)??s.callee
    for(const k of hooks)if(it[k])it[k]=map.get(it[k])??it[k]
    doc.items.push(it)
  }
}
export function moveItems(doc:Library,ids:string[],to:string|null){
  if(to&&descendants(doc.items,ids).has(to))return
  for(const it of doc.items)if(ids.includes(it.id)&&it.parent!==to){
    it.name=unique(doc.items,to,it.name)
    it.parent=to
  }
}
export function recycle(doc:Library,ids:string[]){
  const all=descendants(doc.items,ids)
  const items=doc.items.filter(i=>all.has(i.id))
  for(const it of items)close(doc,it.id)
  doc.items=doc.items.filter(i=>!all.has(i.id))
  ;(doc.trash??=[]).unshift({id:crypto.randomUUID(),roots:ids,items})
}
export function restore(doc:Library,id:string){
  const entry=doc.trash?.find(t=>t.id===id)
  if(!entry)return
  for(const it of entry.items){
    if(entry.roots.includes(it.id)){
      if(it.parent&&!doc.items.some(i=>i.id===it.parent))it.parent=null
      it.name=unique(doc.items,it.parent,it.name)
    }
    doc.items.push(it)
  }
  doc.trash=doc.trash!.filter(t=>t.id!==id)
}
