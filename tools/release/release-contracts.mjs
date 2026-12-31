// The contract is evidence about a particular release input, never a second
// version ledger. Only a delivered snapshot can turn a finding into a gate.
import {readFileSync,existsSync} from 'node:fs'
import {fileURLToPath} from 'node:url'
import path from 'node:path'
import {sourceInventory} from './release-sources.mjs'
import {contractDigest} from '../../sdk/service.mjs'
import {difference,minimumVersion,levels,highest} from './contract-diff.mjs'

const root=fileURLToPath(new URL('../../',import.meta.url))
const source=name=>existsSync(path.join(root,name))?readFileSync(path.join(root,name),'utf8'):undefined
const host='rmt-workbench'
const names=v=>Object.keys(v??{}).sort()
const set=items=>[...new Set(items??[])].sort()
const pick=(obj,keys)=>Object.fromEntries(keys.filter(k=>Object.hasOwn(obj??{},k)).map(k=>[k,obj[k]]))
const sortedMap=(items,fn)=>Object.fromEntries(names(items).map(name=>[name,fn(items[name],name)]))
const scopes=items=>sortedMap(items,set)
const same=(a,b)=>JSON.stringify(ordered(a))===JSON.stringify(ordered(b))
function ordered(value){
  if(Array.isArray(value))return value.map(ordered)
  if(value&&typeof value==='object')return sortedMap(value,ordered)
  return value
}
// Only fields with declared set semantics are sorted. Tuple fields, examples
// and ordered effects must never silently change meaning in a normalization.
function shape(value){
  if(!value||typeof value!=='object')return value
  if(Array.isArray(value))return value.map(shape)
  const out=sortedMap(value,shape)
  if(Array.isArray(out.anyOf))out.anyOf.sort((a,b)=>JSON.stringify(a)<JSON.stringify(b)?-1:JSON.stringify(a)>JSON.stringify(b)?1:0)
  for(const key of ['required','enum','type'])if(Array.isArray(out[key]))out[key]=set(out[key])
  return out
}
function operation(rule){
  const result=pick(rule,['approval','runAuthority','picker','timeout','receipt','cancel','effect','delegation','task'])
  if(rule.skills)result.skills={...rule.skills,modes:set(rule.skills.modes)}
  if(rule.optional)result.optional=true
  for(const field of ['params','result'])if(rule[field])result[field]=shape(rule[field])
  if(rule.write)result.write=true
  if(rule.requires?.length)result.requires=set(rule.requires)
  return result
}
const range=v=>typeof v==='string'?v.split(',').map(p=>p.trim().replace(/^([<>=~^]+)\s+/,'$1')).sort().join(','):v
// Exact tool identities are sets. A name or a server alone is insufficient
// to establish which consumer or grant can be affected.
const toolList=list=>list?.map(item=>ordered(item)).sort((a,b)=>JSON.stringify(a)<JSON.stringify(b)?-1:JSON.stringify(a)>JSON.stringify(b)?1:0)
const toolGrants=sets=>sortedMap(sets,v=>v?.tools?{...v,tools:toolList(v.tools)}:v)
function serviceSurface(spec){
  const contract=spec.contract??{}
  const lifecycle=pick(contract,['initializer','resume','quiesce','drain','startup','publisher','contractId'])
  if(lifecycle.startup?.requiredTools)lifecycle.startup={...lifecycle.startup,requiredTools:sortedMap(lifecycle.startup.requiredTools,toolList)}
  if(spec.background)lifecycle.background=true
  if(spec.taskSource)lifecycle.taskSource=spec.taskSource
  return {
    methods:sortedMap(contract.operations,operation),events:sortedMap(contract.events,shape),lifecycle,
    permissions:{service:set(spec.permissions),environment:set(spec.environment),
      ...(spec.inputs?{inputs:set(spec.inputs)}:{}),
      ...(spec.links?{links:sortedMap(spec.links,ref=>({...ref,permissions:set(ref.permissions),operations:set(ref.operations)}))}:{}),
      authorization:set(contract.requires),toolSets:toolGrants(contract.toolSets),shortcuts:!!contract.shortcuts},
    ...(contract.contractId?{registrationDigest:contractDigest(contract)}:{})
  }
}
export function publicContract(extension={},platform={}){
  const {frontend:f={},runtimeService:r={},requires={}}=extension
  const service=serviceSurface(r)
  const channels=r.channels&&sortedMap(r.channels,serviceSurface)
  const api={}
  for(const type of ['frontend','workbench','runtimeService'])if(extension[type]?.api!=null)api[type]=extension[type].api
  const dependencies={...requires,capabilities:set(requires.capabilities)}
  if(requires.host)dependencies.host=range(requires.host)
  if(requires.runtime)dependencies.runtime=sortedMap(requires.runtime,range)
  if(requires.platform){
    dependencies.platform={...requires.platform}
    for(const key of ['desktop','optionalDesktop'])if(requires.platform[key])dependencies.platform[key]=set(requires.platform[key])
  }
  if(f.taskSource&&!service.lifecycle.taskSource)service.lifecycle.taskSource=f.taskSource
  const coverage=[]
  if(!Object.keys(api).length&&!platform.api)coverage.push('未提供可验证的插件协议')
  if(r.api)for(const [name,surface] of Object.entries(channels??{'':service})){
    const prefix=name?name+' · ':''
    const spec=name?r.channels[name]:r
    if(!Object.keys(surface.methods).length||Object.values(surface.methods).some(m=>!m.params||!m.result))
      coverage.push(prefix+'参数和返回结构仅覆盖已声明部分')
    if(!surface.lifecycle.contractId)coverage.push(prefix+'清单只列出可验证的方法规则，实际注册集合未核对')
    if(!spec.contract?.events)coverage.push(prefix+'未提供完整事件结构')
  }
  if(f.provides)coverage.push('界面服务没有机器可读的方法表')
  if(extension.services||platform.tools||extension.views||extension.tools||extension.toolMetadata)coverage.push('MCP 运行时发现和工具结构待核对')
  return ordered({
    schema:1,api:platform.api??api,capabilities:set(platform.capabilities),
    provides:{...f.provides,...r.provides},runtimeProvides:r.provides??{},
    requiresServices:f.requiresServices??{},uses:f.uses??{},
    requiredOperations:scopes(f.requiredOperations),initializesServices:f.initializesServices??{},
    ...(f.serviceContracts?{serviceContracts:f.serviceContracts}:{}),
    ...service,...(channels?{channels}:{}),
    dependencies,permissions:{frontend:set(f.permissions),...service.permissions,
      ...(f.toolDelegations?{toolDelegations:sortedMap(f.toolDelegations,methods=>
        sortedMap(methods,grant=>({tool:grant.tool,deliver:set(grant.deliver)})))}:{}),
      ...(extension.delegatedOutputs?{delegatedOutputs:scopes(extension.delegatedOutputs)}:{}),
      grants:scopes(f.servicePermissions)},
    commands:set(f.commands?.map(v=>v.id)),calls:set(f.calls),listens:set(f.listens),
    tools:set(platform.tools??[...Object.keys(extension.tools??{}),...Object.values(extension.toolMetadata??{}).flatMap(Object.keys)]),
    ...(extension.toolAudiences?{toolAudiences:scopes(extension.toolAudiences)}:{}),
    coverage
  })
}

function hostContract(json){
  const host=json('src/platform/host.json')
  if(!host)return
  const capabilities=scopes(host.capabilities)
  const doc=publicContract({},{api:host.api,capabilities:capabilities.all})
  doc.platformCapabilities=capabilities
  if(host.desktop)doc.desktop=scopes(host.desktop)
  doc.handshake=scopes(host.workbenchHandshake)
  doc.coverage.push('宿主仅覆盖已声明的协议及平台能力，SDK 行为及历史迁移另行核对')
  return ordered(doc)
}

export function snapshots(inventory=sourceInventory(),read=source){
  const json=file=>{const text=read(file);return text===undefined?undefined:JSON.parse(text)}
  const selected=json('packs/bundled.json')??[]
  const bundled=new Map(selected.map(pack=>[pack.name,pack]))
  // 读取旧提交快照时，工具策略仍与发行信息同表。
  const policy=new Map((json('crates/tool-contract/src/policy.json')??selected).map(pack=>[pack.name,pack]))
  const out=new Map()
  for(const [name,item] of inventory){
    if(name===host){
      const doc=hostContract(json)
      if(doc)out.set(name,doc)
      continue
    }
    const manifest=[...item.entries.keys()].find(p=>p.endsWith('/plugin.json'))
    if(manifest){
      const doc=json(manifest)
      if(doc?.name===name&&doc.version===item.version){
        const contract=publicContract(doc.extensions?.['local.rmt.workbench'])
        if(item.target)contract.distributionTarget=item.target
        out.set(name,contract)
      }
      continue
    }
    const pack=bundled.get(name)
    const settings=json('packs/'+name.replace(/^rmt-/,'')+'/workbench.json')
    const doc=publicContract(settings,pack?{tools:Object.keys(policy.get(name)?.tools??{})}:{})
    if(pack?.platform)doc.distributionTarget={os:pack.platform}
    out.set(name,doc)
  }
  return out
}

// The old graph matters even when both parties are upgraded in this checkout.
// Explicitly keep the historical source reference separate from a release.
function oldGraph(baseline,reference){
  const tracked=new Map()
  for(const [name,old] of Object.entries(baseline)){
    const ref=reference?.packages?.[name]
    if(old.contract?.schema===1)tracked.set(name,{contract:old.contract,origin:'delivered'})
    else if(ref?.contract?.schema===1&&ref.version===old.version&&ref.sha256===old.sha256)
      tracked.set(name,{contract:ref.contract,origin:'source'})
  }
  return tracked
}
function consumers(name,old,graph){
  const services=names(old?.provides)
  const affected=[]
  for(const [owner,{contract}] of graph){
    if(owner===name)continue
    const links=[]
    if(name===host&&(Object.keys(contract.api).length||contract.dependencies.host||
      contract.dependencies.capabilities.length))links.push('host '+(contract.dependencies.host??'*'))
    for(const id of services){
      const version=old.provides[id]
      const offered=(old.channels?.[id]??old).lifecycle
      const required=contract.serviceContracts?.[id]
      if(required&&offered?.publisher&&(offered.publisher!==required.publisher||offered.contractId!==required.contractId))continue
      if(contract.requiresServices[id]===version)links.push(id+' v'+version+' 必需')
      if(contract.uses[id]===version)links.push(id+' v'+version+' 可选')
      if(Object.hasOwn(contract.permissions.grants,id))links.push(id+' 授权')
      if(contract.requiredOperations[id]?.length)links.push('必需方法 '+contract.requiredOperations[id].join('/'))
    }
    for(const command of old?.commands??[])if(contract.calls.includes(command))links.push(command)
    for(const [id,part] of Object.entries(contract.channels??{'':contract})){
      const prefix=id?id+' · ':''
      for(const [target,link] of Object.entries(part.permissions.links??{})){
        const offered=(old?.channels?.[target]??old)?.lifecycle
        if(old?.runtimeProvides?.[target]===link.version&&offered?.publisher===link.publisher&&offered.contractId===link.contractId)
          links.push(prefix+'服务依赖 '+target+' v'+link.version+' · '+link.operations.join('/'))
      }
      for(const [alias,tools] of Object.entries(part.lifecycle.startup?.requiredTools??{}))
        if(tools.some(tool=>tool.plugin===name))links.push(prefix+'启动工具 '+alias)
      for(const [alias,set] of Object.entries(part.permissions.toolSets))
        if(set?.tools?.some(tool=>tool.plugin===name))links.push(prefix+'工具授权 '+alias)
    }
    if(links.length)affected.push({name:owner,links})
  }
  return affected
}
export function assessContracts(current,baseline,contracts,{reference,impacts={},only,bundle=false}={}){
  const graph=oldGraph(baseline,reference)
  const rows=[]
  for(const [name,item] of current){
    if(only&&name!==only||bundle&&!item.bundled)continue
    const old=baseline[name],record=graph.get(name),before=record?.contract,after=contracts.get(name)
    if(old&&old.sha256===item.sha256&&old.version===item.version&&(!before||same(before,after)))continue
    const evidence=record?.origin??'unknown'
    const comparison=before&&after?difference(before,after):
      {level:'unknown',reasons:[old?'没有可比的结构快照':'首次登记'],reviews:[],breaks:[]}
    const manual=impacts[name]?.version===item.version&&impacts[name].from===old?.version?impacts[name]:undefined
    if(manual&&(!levels.slice(1).includes(manual.level)||!manual.reason?.trim()))
      throw Error(name+' 的人工兼容性声明无效')
    const level=manual&&comparison.level!=='unknown'?highest(comparison.level,manual.level):comparison.level
    const gaps=[...(after?.coverage??['未能读取当前声明'])]
    if(evidence==='source')gaps.push('仅有源码对照 '+reference.commit.slice(0,7)+'，未核实渠道交付')
    if(evidence==='unknown')gaps.push('无法推断历史兼容性')
    if(!manual)gaps.push('行为、权限和迁移影响待人工确认')
    rows.push({...comparison,name,from:old?.version,to:item.version,level,minimum:minimumVersion(old?.version,level),
      before:{api:before?.api,provides:before?.provides,runtimeProvides:before?.runtimeProvides},after:{api:after?.api,provides:after?.provides,runtimeProvides:after?.runtimeProvides},
      consumers:consumers(name,before,graph),evidence,gaps,manual})
  }
  return rows
}

export function report(rows,log=console.log){
  for(const row of rows){
    const {name,from,to,minimum,level,reasons,reviews,after,before,consumers,gaps,manual}=row
    log(name+'  '+(from??'首次')+' → '+to+'   最低建议 '+(minimum??'未知')+' ('+level+')')
    log('  依据  '+reasons.join('，'))
    log('  协议及服务  '+JSON.stringify(before)+' → '+JSON.stringify(after))
    log('  原消费者  '+(consumers.map(c=>c.name+' ['+c.links.join(', ')+']').join('，')||'无可核实的直接引用'))
    if(reviews.length)log('  需核对  '+reviews.join('，'))
    if(gaps.length)log('  证据边界  '+gaps.join('，'))
    if(level==='major')log('  迁移  评估并同步接口或服务主版本，向旧消费者提供迁移说明')
    if(manual)log('  变更声明  '+manual.level+' · '+manual.reason)
    if(manual?.migration)log('  迁移说明  '+manual.migration)
  }
}
