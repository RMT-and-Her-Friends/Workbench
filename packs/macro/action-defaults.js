import {captureForm,savedDefinition} from './tool-definition.js'
import {h} from '../../sdk/core.js'
import {walkSteps} from './step-links.js'

export const bindingKey=spec=>JSON.stringify([spec.plugin,spec.server,spec.rawName,savedDefinition(spec)])
export function inheritable(spec){
  const fields=spec?.macro?.inheritable
  return Array.isArray(fields)?fields.filter(k=>typeof k==='string'&&Object.hasOwn(spec.parameters?.properties??{},k)&&
    !Object.hasOwn(spec.parameters.properties[k],'const')&&!['__proto__','constructor','prototype'].includes(k)):[]
}
export function effective(library,item,spec,field){
  const key=bindingKey(spec)
  for(let at=item;at;at=library.items.find(m=>m.id===at.parent)){
    const args=at.actionDefaults?.[key]
    if(args&&Object.hasOwn(args,field))return {source:at.name,value:args[field]}
  }
  const defaults=library.settings?.actionDefaults?.[key]
  if(defaults&&Object.hasOwn(defaults,field))return {source:'宏设置',value:defaults[field]}
  return {source:spec.plugin,value:spec.parameters.properties[field].default}
}
const pretty=value=>value===undefined?'未指定':JSON.stringify(value)
export function setField(args,key,value){
  if(value===undefined)delete args[key]
  else args[key]=structuredClone(value)
}
export function sameContract(a,b){
  const x=a.macro?.actionContract,y=b.macro?.actionContract
  const valid=value=>typeof value==='string'&&value.length>0&&value===value.trim()&&!/[\x00-\x1f\x7f]/.test(value)
  return valid(x?.publisher)&&valid(x.id)&&Number.isSafeInteger(x.major)&&x.major>0&&
    y?.publisher===x.publisher&&y.id===x.id&&y.major===x.major
}
export function stepDefaults({node,spec,library,item,tools,commit,validate,button}){
  const panel=h('details','mt-inherit',h('summary','','执行提供方与参数来源'))
  panel.append(h('p','',spec.plugin+' / '+spec.server+' / '+spec.rawName))
  const fields=inheritable(spec)
  for(const key of fields){
    const {value,source}=effective(library,item,spec,key)
    const linked=node.inheritFields?.includes(key)
    const different=pretty(node.args[key])!==pretty(value)
    const text=key+' · '+(linked?source:'本步骤')+' '+pretty(node.args[key])
    const toggle=button('inherit-parameter',linked&&!different?'改为本步独立值':'继承 '+source+' '+pretty(value),()=>{
      const names=new Set(node.inheritFields??[])
      if(linked&&!different)names.delete(key)
      else {names.add(key);setField(node.args,key,value)}
      if(names.size)node.inheritFields=[...names]
      else delete node.inheritFields
      commit()
    })
    panel.append(h('div','mt-line',text,toggle))
  }
  const catalog=typeof tools==='function'?tools:()=>tools
  for(const other of catalog().filter(t=>t!==spec&&!t.blocked&&!t.flow&&sameContract(spec,t)&&bindingKey(t)!==bindingKey(spec))){
    const target=h('details','',h('summary','','切换至 '+other.plugin+' / '+other.server+' / '+other.rawName))
    const snapshot=t=>pretty([bindingKey(node),node.args,node.drafts,node.inheritFields,bindingKey(t),
      t.definition,t.parameters,t.macro,t.readOnly,t.localOnly,t.destructive])
    const reviewed=snapshot(other)
    const contract=other.macro.actionContract
    target.append(h('p','','契约声明 · '+contract.publisher+' / '+contract.id+' v'+contract.major))
    const replacement={plugin:other.plugin,server:other.server,rawName:other.rawName,definition:savedDefinition(other),title:other.title||other.rawName}
    captureForm(replacement,other)
    const fields=other.parameters?.properties??{}
    const unknown=Object.keys(node.args).filter(k=>!Object.hasOwn(fields,k))
    const problem=unknown.length&&other.parameters?.additionalProperties===false?
      '新定义不接受以下字段，请先处理：'+unknown.join('、'):validate({...node,...replacement},other)
    const keys=new Set([...Object.keys(spec.parameters?.properties??{}),...Object.keys(fields)])
    for(const key of keys){
      const describe=s=>{
        const p=s.parameters
        if(!Object.hasOwn(p?.properties??{},key))return '未声明'
        const rule=p.properties[key]
        return (rule?.type??'任意')+(p.required?.includes(key)?' 必填':' 可选')+
          (Object.hasOwn(rule??{},'default')?' 默认 '+pretty(rule.default):'')+
          (rule?.enum?' 可选 '+pretty(rule.enum):'')+
          (rule?.minimum!=null?' 最小 '+rule.minimum:'')+(rule?.maximum!=null?' 最大 '+rule.maximum:'')+
          (rule?.minLength!=null?' 最短 '+rule.minLength:'')+(rule?.maxLength!=null?' 最长 '+rule.maxLength:'')
      }
      const from=describe(spec),to=describe(other)
      if(from!==to)target.append(h('p','',key+' · '+from+' → '+to))
    }
    if(unknown.length&&!problem)target.append(h('p','','新定义未声明以下字段，请核对其含义：'+unknown.join('、')))
    target.append(h('p','','保留以下参数为独立值，重新核对目标与授权。声明的契约相同，尚未验证行为。'),h('pre','',pretty(node.args)))
    if(problem)target.append(h('p','','参数核对未通过 · '+problem))
    else target.append(h('p','','当前参数核对通过，运行前仍需服务验证。'),button('switch-provider','确认切换本步骤',()=>{
      const candidates=catalog().filter(t=>!t.blocked&&!t.flow&&bindingKey(t)===bindingKey(other)&&sameContract(spec,t)&&snapshot(t)===reviewed)
      if(candidates.length!==1||validate({...node,...replacement},candidates[0])){
        target.append(h('p','','参数或定义已变更，请重新打开步骤核对。'))
        return
      }
      delete node.actionForm
      Object.assign(node,replacement)
      delete node.inheritFields
      commit()
    }))
    panel.append(target)
  }
  return panel
}

export function defaultEditor(library,tools,path,changed){
  const available=tools.filter(t=>!t.flow&&inheritable(t).length)
  const panel=h('details','mt-inherit',h('summary','','动作默认参数与执行目标'))
  const scope=h('select'),action=h('select'),rows=h('div')
  scope.ariaLabel='默认值范围'
  action.ariaLabel='动作提供方'
  scope.add(new Option('宏设置',''))
  for(const item of library.items)scope.add(new Option(path(item).join(' / '),item.id))
  for(const [i,t] of available.entries())action.add(new Option(t.plugin+' / '+(t.title||t.rawName),i))
  panel.append(h('div','mt-line',scope,action),h('p','','填写 JSON 值，字符串需要双引号。留空恢复继承。只有步骤中明确选择继承的参数会随之改变。'),rows)
  const edits=new Map()
  let sync=()=>true
  function show(){
    const spec=available[action.value]
    if(!spec){rows.textContent='没有已声明可继承参数的动作。';return}
    const owner=library.items.find(i=>i.id===scope.value)
    const key=bindingKey(spec)
    const id=owner?.id??''
    const defaults=edits.get(id)??structuredClone((owner??library.settings)?.actionDefaults??{})
    rows.replaceChildren()
    const checks=[]
    for(const name of inheritable(spec)){
      const rule=spec.parameters.properties[name]
      const value=defaults[key]?.[name]
      const field=h('input')
      field.ariaLabel=name
      field.placeholder='留空向上继承'
      field.value=value===undefined?'':JSON.stringify(value)
      const status=h('small')
      const refresh=()=>{
        const lib=draft()
        const result=effective(lib,owner?lib.items.find(i=>i.id===id):null,spec,name)
        status.textContent=result.source+' · '+pretty(result.value)
      }
      if(rule.enum)field.title=rule.enum.map(pretty).join(' / ')
      field.oninput=()=>{
        let next
        try{next=field.value.trim()?JSON.parse(field.value):undefined}
        catch{field.setCustomValidity('请输入有效 JSON 值');field.reportValidity();return}
        if(next!==undefined&&((rule.enum&&!rule.enum.includes(next))||
            (rule.type==='integer'&&!Number.isInteger(next))||
            (rule.type==='boolean'&&typeof next!=='boolean')||
            (rule.type==='string'&&typeof next!=='string'&&!(name==='window_id'&&next?.$window))||
            next<rule.minimum||next>rule.maximum)){
          field.setCustomValidity('请核对参数类型、范围或可选值')
          field.reportValidity()
          return
        }
        field.setCustomValidity('')
        edits.set(id,defaults)
        setField(defaults[key]??={},name,next)
        changed()
        refresh()
      }
      checks.push(field)
      rows.append(h('label','mt-line',rule.title||name,field,status))
      refresh()
    }
    sync=()=>checks.every(el=>el.reportValidity())
  }
  function draft(){
    return {...library,settings:{...library.settings,actionDefaults:edits.get('')??library.settings?.actionDefaults},
      items:library.items.map(m=>edits.has(m.id)?{...m,actionDefaults:edits.get(m.id)}:{...m})}
  }
  let previous=[scope.value,action.value]
  scope.onchange=action.onchange=()=>{
    if(!sync()){[scope.value,action.value]=previous;return}
    previous=[scope.value,action.value]
    show()
  }
  show()
  return {panel,draft,valid:()=>sync()!==false}
}


// Only touch linked fields on executable tool nodes. A tool-shaped literal
// in args is data. Keep the original tree intact until the write receipt.
export function previewDefaults(draft,tools,walk,validate,scope){
  const changes=[]
  const specs=new Map(tools.map(t=>[bindingKey(t),t]))
  for(const item of draft.items){
    if(item.kind!=='macro'||scope&&!scope.has(item.id))continue
    const steps=structuredClone(item.steps)
    const count=changes.length
    walk(steps,(node,order)=>{
      if(node.kind!=='tool'||!Array.isArray(node.inheritFields))return
      const spec=specs.get(bindingKey(node))
      if(!spec)return
      const allowed=inheritable(spec)
      if(!node.inheritFields.every(k=>allowed.includes(k)))return
      node.args=structuredClone(node.args)
      const before=changes.length
      for(const field of node.inheritFields){
        if(!allowed.includes(field))continue
        const {value,source}=effective(draft,item,spec,field)
        if(pretty(value)===pretty(node.args[field]))continue
        changes.push(item.name+' · '+order+' · '+field+'   '+pretty(node.args[field])+' → '+pretty(value)+'（'+source+'）')
        setField(node.args,field,value)
      }
      if(changes.length>before){
        const issue=validate(node,spec)
        if(issue)throw Error(item.name+' · '+order+' · '+issue)
      }
    })
    if(changes.length!==count)item.steps=steps
  }
  return changes
}

// 仅对移动子树重算继承，调用方列入预览但不改写。保留原对象供写入回执核对。
export function previewMove(library,item,parent,tools,validate){
  const byId=new Map(library.items.map(m=>[m.id,m]))
  if(byId.get(item.id)!==item||parent!=null&&byId.get(parent)?.kind!=='folder')throw Error('移动目标已变化。')
  const moved=new Set([item.id]),children=new Map(),callers=new Map()
  function append(map,key,value){
    if(!map.has(key))map.set(key,new Set())
    map.get(key).add(value)
  }
  for(const m of library.items){
    append(children,m.parent,m.id)
    if(m.kind==='macro')walkSteps(m.steps,n=>{if(n.kind==='call')append(callers,n.macroId,m.id)})
  }
  for(const id of moved)for(const child of children.get(id)??[])moved.add(child)
  if(moved.has(parent))throw Error('不能移入自身或下级文件夹。')
  const draft={...library,items:library.items.map(m=>moved.has(m.id)?{...m}:m)}
  const next=new Map(draft.items.map(m=>[m.id,m]))
  next.get(item.id).parent=parent
  const limit=(map,id)=>{
    for(let m=map.get(id);m;m=map.get(m.parent))if(m.maxInstances!=null)return m.maxInstances
    return library.settings?.maxInstances??1
  }
  const changes=[],affected=new Set(),known=new Set(tools.map(bindingKey))
  for(const id of moved){
    const m=byId.get(id)
    if(m.kind!=='macro')continue
    const before=limit(byId,id),after=limit(next,id)
    if(before!==after)changes.push(m.name+' · 并发上限 '+before+' → '+after)
    walkSteps(m.steps,(node,order)=>{
      if(node.kind==='tool'&&node.inheritFields?.length&&!known.has(bindingKey(node)))
        changes.push(m.name+' · '+order+' · 提供方不可用，继承值未核验，保留原参数。')
    })
    affected.add(id)
  }
  for(const line of previewDefaults(draft,tools,walkSteps,validate,moved))changes.push(line)
  for(const id of affected)for(const caller of callers.get(id)??[]){
    if(affected.has(caller))continue
    affected.add(caller)
    changes.push('调用方 · '+byId.get(caller).name)
  }
  return {draft,changes}
}

export function previewImport(plan,settings,tools,validate){
  const available=tools.filter(t=>!t.blocked)
  const specs=new Map(available.map(t=>[bindingKey(t),t]))
  const changes=[]
  for(const item of plan.items){
    if(item.kind!=='macro')continue
    walkSteps(item.steps,(node,order)=>{
      if(node.kind!=='tool'||!node.inheritFields)return
      const spec=specs.get(bindingKey(node))
      const allowed=inheritable(spec)
      const fields=node.inheritFields.join('、')
      const verified=node.inheritFields.every(k=>allowed.includes(k))
      changes.push(item.name+' · '+order+' · '+fields+(verified?' 将跟随目标设置':' 继承未核验，保留原值'))
    })
  }
  if(changes.length){
    for(const line of previewDefaults({items:plan.items,settings},available,walkSteps,validate))changes.push(line)
  }
  return changes
}

// 对接收方重新核对与继承相关的定义。已展示的导入计划不随后台目录刷新而改变。
export function reviewImport(plan,settings,tools,validate){
  const keys=new Set()
  for(const m of plan.items)if(m.kind==='macro')walkSteps(m.steps,n=>{
    if(n.kind==='tool'&&n.inheritFields?.length)keys.add(bindingKey(n))
  })
  const stamp=list=>JSON.stringify(list.filter(t=>keys.has(bindingKey(t))).map(t=>[bindingKey(t),t.blocked,t.macro?.inheritable,t.parameters]))
  const source=tools(),before=stamp(source)
  const changes=previewImport(plan,settings,source,validate)
  return {changes,verify(){
    if(before!==stamp(tools()))throw Error('目标动作定义已变化，请重新导入并核对参数。')
  }}
}

export function followOption(items){
  const check=h('input')
  check.type='checkbox'
  check.dataset.role='export-follow-defaults'
  const label=h('label','',check,'让已继承的参数跟随导入环境。默认固定当前保存值，旧版读取器只使用保存值。')
  label.hidden=true
  for(const item of items){
    if(item.kind==='macro')walkSteps(item.steps,n=>{if(n.kind==='tool'&&n.inheritFields?.length)label.hidden=false})
  }
  return {check,label}
}
