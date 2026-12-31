// Compare normalized declarations. Unknown behavior is reviewed separately;
// never infer a protocol break from a source hash or missing schema.
import {isDeepStrictEqual as same} from 'node:util'

const names=object=>Object.keys(object??{}).sort()
const without=(object,keys)=>Object.fromEntries(Object.entries(object).filter(([k])=>!keys.includes(k)))
const absent=(left=[],right=[])=>left.filter(v=>!right.includes(v))
export const levels=['unchanged','patch','minor','major']
export const highest=(one,two)=>levels[Math.max(levels.indexOf(one),levels.indexOf(two))]

export function minimumVersion(from,level){
  if(!from||!levels.includes(level))return null
  if(level==='unchanged')return from
  const [x,y,z]=from.split(/[-+]/)[0].split('.').map(BigInt)
  if(level==='major')return String(x+1n)+'.0.0'
  if(level==='minor')return x+'.'+(y+1n)+'.0'
  return x+'.'+y+'.'+(from.split('+')[0].includes('-')?z:z+1n)
}

// Parameters are accepted by a provider, results and events by its consumers.
// A wider numeric input is compatible, the same widening in a result is not.
function compareShape(a,b,input,label,change){
  if(same(a,b))return
  if(!a||!b){change('review',label+' 的结构覆盖范围变化');return}
  const [accepted,offered]=input?[b,a]:[a,b]
  if(a.anyOf||b.anyOf){
    const choices=shape=>shape.anyOf??[shape]
    const subset=(one,two)=>choices(one).every(x=>choices(two).some(y=>same(x,y)))
    if(subset(offered,accepted)&&subset(accepted,offered))return
    // Every possible value needs a receiver. Compare nested fields only
    // within a matching type. Overlapping alternatives can jointly cover a
    // branch, so do not claim a break on an ambiguous split without review.
    const variants=shape=>choices(shape).flatMap(x=>x.anyOf?variants(x):[x])
    const receivers=variants(accepted)
    let review=false
    for(const branch of variants(offered)){
      const matches=receivers.filter(x=>x.type===branch.type||x.type==='number'&&branch.type==='integer')
      const outcomes=matches.map(x=>{
        const issues=new Set()
        compareShape(input?branch:x,input?x:branch,input,label,level=>issues.add(level))
        return issues.has('major')?'major':issues.has('review')?'review':'compatible'
      })
      if(outcomes.includes('compatible'))continue
      if(!matches.length||matches.length===1&&outcomes[0]==='major'){
        change('major',label+' 存在不再兼容的结构分支')
        return
      }
      review=true
    }
    if(review)change('review',label+' 的结构分支需要逐项核对')
    else change('minor',label+' 兼容的结构分支变化')
    return
  }
  if(a.maxProperties!==b.maxProperties)
    change((accepted.maxProperties??Infinity)<(offered.maxProperties??Infinity)?'major':'minor',label+' 对象字段数上限变化')
  if(!same(a.type,b.type)){
    if(!a.type||!b.type)change('review',label+' 的类型声明变化')
    else if(accepted.type==='number'&&offered.type==='integer')change('minor',label+' 兼容的数值范围变化')
    else change('major',label+' 类型从 '+a.type+' 变为 '+b.type)
    return
  }
  if(!same(a.enum,b.enum)){
    const lost=accepted.enum&&(!offered.enum||absent(offered.enum,accepted.enum).length)
    change(lost?'major':'minor',label+(input?' 可接受的输入值变化':' 可能返回的取值变化'))
  }
  for(const key of absent(accepted.required,offered.required))
    change('major',label+(input?' 新增必填参数 ':' 不再保证返回 ')+key)
  for(const key of absent(offered.required,accepted.required))
    change('minor',label+(input?' 参数改为可选 ':' 新增返回保证 ')+key)
  for(const key of names(a.properties)){
    if(!Object.hasOwn(b.properties??{},key)){
      // Extra object keys remain legal. Removal of the declared meaning of
      // an optional input still needs assessment by the API owner.
      if(!input||b.additionalProperties===false)change('major',label+' 删除字段 '+key)
      else change('review',label+' 不再声明输入字段 '+key)
    }else compareShape(a.properties[key],b.properties[key],input,label+'.'+key,change)
  }
  for(const key of names(b.properties))if(!Object.hasOwn(a.properties??{},key)&&!b.required?.includes(key))
    change('minor',label+' 新增可选字段 '+key)
  if(a.items||b.items)compareShape(a.items,b.items,input,label+'[]',change)
  const other=value=>without(value,['type','enum','required','properties','items','maxProperties'])
  if(!same(other(a),other(b)))change('review',label+' 的其他值约束变化')
}

// A client binds the actual tool and the exact set of delivered fields.
// Renaming an internal alias alone does not invalidate that declaration.
function delegation(contract,method){
  if(!method.delegation)return null
  return {selection:contract.permissions?.toolSets?.[method.delegation.toolSet],
    fields:method.result?.required}
}

function skillScope(contract,rule){
  return {selection:rule.selection,tools:contract.permissions?.toolSets?.[rule.toolSet]}
}

function contractChanges(before,after,record){
  if((before.lifecycle?.publisher||after.lifecycle?.publisher)&&
    (before.lifecycle?.publisher!==after.lifecycle?.publisher||
      before.lifecycle?.contractId!==after.lifecycle?.contractId))
    record('major','服务契约的发布者或标识变化，原绑定无法继续使用','service')
  for(const key of ['api','provides','methods','events']){
    const old=before[key]??{},now=after[key]??{}
    const wire=key==='methods'||key==='events'
    for(const name of names(old)){
      const label=key+'.'+name
      const add=(severity,text)=>record(severity,text,wire?'service':key)
      if(!Object.hasOwn(now,name)){add('major','删除 '+label);continue}
      if(same(old[name],now[name]))continue
      if(!wire){
        add('major',label+' '+old[name]+' → '+now[name])
      }else if(key==='events')compareShape(old[name],now[name],false,label,add)
      else{
        for(const field of ['params','result'])
          compareShape(old[name][field],now[name][field],field==='params',label+'.'+field,add)
        // Match registration negotiation. A previously guaranteed handler can
        // now be absent in a successful handshake, even if its name remains.
        // Legacy manifests and host-provided pickers make no such promise.
        const checked=before.lifecycle?.contractId&&after.lifecycle?.contractId&&
          !old[name].picker&&!now[name].picker
        if(checked&&!!old[name].optional!==!!now[name].optional){
          if(now[name].optional)add('major',label+' 不再保证注册')
          else add('minor',label+' 新增必需注册保证')
        }
        if(!same(old[name].task,now[name].task)){
          if(!old[name].task&&now[name].task?.opens)add('minor',label+' 新增任务发起关联')
          else add('major',label+' 的任务关联范围或跟进条件变化')
        }
        const behavior=rule=>without(rule,checked?['params','result','optional','task']:['params','result','task'])
        if(!same(behavior(old[name]),behavior(now[name])))add('review',label+' 的授权、派发或执行语义变化')
      }
    }
    for(const name of names(now))if(!Object.hasOwn(old,name))record('minor','新增 '+key+'.'+name)
  }
  // The alias can stay unchanged while its target changes in permissions.
  for(const name of names(before.methods)){
    if(!Object.hasOwn(after.methods??{},name))continue
    if(!same(delegation(before,before.methods[name]),delegation(after,after.methods[name])))
      record('major','methods.'+name+' 的委托条件、工具目标或交付字段不再匹配旧调用方','service')
    const old=before.methods[name].skills,now=after.methods[name].skills
    if(old&&(!now||absent(old.modes,now.modes).length||!same(skillScope(before,old),skillScope(after,now))))
      record('major','methods.'+name+' 不再接受原技能模式或原工具选择范围','service')
    else if(now&&(!old||absent(now.modes,old.modes).length))
      record('minor','methods.'+name+' 新增可选技能交付模式','service')
  }
  const oldOutputs=before.permissions?.delegatedOutputs,newOutputs=after.permissions?.delegatedOutputs
  for(const tool of names(oldOutputs)){
    for(const field of absent(oldOutputs[tool],newOutputs?.[tool]))
      record('major','取消委托交付 '+tool+' 的 '+field,'tools')
  }
  const compareSet=(key,old,now,family)=>{
    for(const id of absent(old,now))record('major','删除 '+key+'.'+id,family)
    for(const id of absent(now,old))record('minor','新增 '+key+'.'+id)
  }
  for(const key of ['commands','tools','capabilities'])compareSet(key,before[key],after[key],key)
  for(const key of ['platformCapabilities','desktop']){
    if(!before[key]||!after[key]){
      if(!same(before[key],after[key]))record('review',key+' 的平台覆盖证据变化')
      continue
    }
    for(const os of new Set([...names(before[key]),...names(after[key])])){
      if(key==='platformCapabilities'&&os==='all')continue
      compareSet(key+'.'+os,before[key][os],after[key][os],key)
    }
  }
  if(before.handshake&&after.handshake){
    compareSet('workbench',before.handshake.available,after.handshake.available,'workbench')
    for(const id of absent(after.handshake.required,before.handshake.required))
      record('major','工作台握手新增必需能力 '+id,'workbench')
    for(const id of absent(before.handshake.required,after.handshake.required))
      record('minor','工作台握手取消必需能力 '+id)
  }
}

function compareSurface(before,after){
  const reasons=[],reviews=[],breaks=new Set()
  let level='patch'
  function record(severity,reason,family){
    if(severity==='review'){reviews.push(reason);return}
    if(severity==='major')breaks.add(family)
    level=highest(level,severity)
    reasons.push(reason)
  }
  contractChanges(before,after,record)
  const review=(label,old,now)=>{
    if(!same(old,now))reviews.push(label+' '+JSON.stringify(old??null)+' → '+JSON.stringify(now??null))
  }
  const previous=before.dependencies??{},current=after.dependencies??{}
  review('支持的宿主范围',previous.host??'*',current.host??'*')
  for(const cap of absent(current.capabilities,previous.capabilities))
    reviews.push('新增必需能力 '+cap+'，不具备此能力的宿主不能启用该包')
  for(const cap of absent(previous.capabilities,current.capabilities))reviews.push('取消必需能力 '+cap)
  for(const [key,label] of Object.entries({runtime:'运行依赖',platform:'适用平台与桌面能力'}))review(label,previous[key],current[key])
  for(const key of new Set([...names(before.permissions),...names(after.permissions)]))
    review('授权范围 '+key+'，核对是否扩大权限',before.permissions?.[key],after.permissions?.[key])
  for(const [key,label] of Object.entries({distributionTarget:'分发目标',requiresServices:'必需服务',
    requiredOperations:'必需方法',serviceContracts:'消费方契约选择',initializesServices:'初始化约定',uses:'可选依赖',calls:'调用的命令',
    listens:'事件订阅',lifecycle:'服务启动或恢复策略'}))review(label,before[key],after[key])
  return {level,reasons,reviews,breaks:[...breaks]}
}

// Compare package declarations once. For transitions to and from a shared
// process compare the same service, even if the old snapshot predates channels.
const servicePermissions=['service','environment','inputs','links','authorization','toolSets','shortcuts']
function packageSurface(doc){
  return {...without(doc,['methods','events','lifecycle']),
    permissions:without(doc.permissions??{},servicePermissions)}
}
function serviceSurfaces(doc){
  if(doc.channels)return doc.channels
  const namesOfServices=names(doc.runtimeProvides)
  if(namesOfServices.length!==1)return {}
  const {methods,events,lifecycle,permissions={}}=doc
  return {[namesOfServices[0]]:{methods,events,lifecycle,permissions:Object.fromEntries(
    servicePermissions.filter(k=>Object.hasOwn(permissions,k)).map(k=>[k,permissions[k]]))}}
}
export function difference(before,after){
  const shared=before.channels||after.channels
  const result=shared?compareSurface(packageSurface(before),packageSurface(after)):compareSurface(before,after)
  if(shared){
    const previous=serviceSurfaces(before),current=serviceSurfaces(after)
    if(!before.channels||!after.channels)result.reviews.push('进程共享方式变化，核对逐项授权和恢复范围')
    for(const id of names(current)){
      if(!Object.hasOwn(previous,id)){
        result.reviews.push(id+' · 新服务需要单独确认权限')
        continue
      }
      const change=compareSurface(previous[id],current[id])
      result.level=highest(result.level,change.level)
      for(const field of ['reasons','reviews'])result[field].push(...change[field].map(text=>id+' · '+text))
      if(change.breaks.includes('service'))result.breaks.push('service:'+id)
    }
  }
  if(!result.reasons.length)result.reasons.push(result.reviews.length?'待核对变更影响':'已覆盖的公开声明保持兼容')
  return result
}

// Only proven breaks against a delivered baseline are enforced. A major
// package number does not make an old service version safe to bind.
export function contractErrors(rows,compareVersions){
  const errors=[]
  for(const row of rows){
    if(row.evidence!=='delivered'||!row.breaks.length)continue
    const {name,to,minimum,before,after,breaks,manual}=row
    if(compareVersions(to,minimum)<0)errors.push(name+' 存在已确认的契约破坏，最低版本 '+minimum+'，当前 '+to)
    if(!manual?.migration?.trim())errors.push(name+' 需要在 release-impact.json 说明旧消费者迁移和回退路径')
    for(const key of ['api','provides'])for(const id of names(before[key])){
      const next=after[key]?.[id], version=before[key][id]
      if(next===undefined)continue
      if(next<version)errors.push(name+' 不能降低 '+key+'.'+id+' 的协议版本')
      if(next===version&&((key==='provides'&&(breaks.includes('service')||breaks.includes('service:'+id))&&Object.hasOwn(before.runtimeProvides??before.provides,id))||
        (key==='api'&&id==='workbench'&&breaks.includes('workbench'))))
        errors.push(name+' 仍以原版本提供已破坏的 '+key+'.'+id+' v'+version+'，请兼容旧契约或提升对应主版本')
    }
  }
  return errors
}
