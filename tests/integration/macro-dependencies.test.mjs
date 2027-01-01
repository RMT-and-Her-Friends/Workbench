import test from 'node:test'
import assert from 'node:assert/strict'
import {automationRows,runDependencies,trustIssues} from '../../packs/macro/dependencies.js'
import {inspectPackage} from '../../packs/macro/package-resources.js'

const meter={plugin:'lab',server:'lab/meter',rawName:'read'}
const tool={...meter,name:'lab_meter_read',group:'external',definition:'tool-v2',macroDefinition:'action-v2'}
const plugin={name:'lab',enabled:true,servers:['meter','backup']}
const online={id:meter.server,online:true}
const inventory={plugins:[plugin],servers:[online],tools:[tool]}
const read=(id,changes={})=>({kind:'tool',id,...meter,definition:tool.macroDefinition,args:{},...changes})
const call=(id,macroId)=>({kind:'call',id,macroId,args:{}})
const macro=(id,steps)=>({kind:'macro',id,name:id,steps})

test('归档受阻时按所属子宏定位步骤，重新核对仍指向触发任务',()=>{
  const parent=macro('timer',[read('move'),call('invoke','child')])
  const child=macro('child',[{kind:'group',id:'group',body:[read('move',{rawName:'archive_files'})]}])
  const notice={blocked:true,revoked:false,ownerId:'child',nodeId:'move',grantId:'prior',
    original:['旧归档目录'],change:'归档目录已变化',action:'重新核对'}
  const rows=automationRows([parent,child],{
    child:{...notice,blocked:false,nodeId:'',grantId:'other'},timer:notice
  })
  assert.deepEqual(rows[0],{...notice,macroId:'timer',order:'1.A1',tool:'archive_files',state:'blocked'})
  assert.equal(rows[1].state,'ready')
  assert.equal(rows[1].order,undefined)
  assert.equal(rows[1].grantId,'other')
})

test('撤销状态优先，子宏移除后不跳到其他宏的同名步骤',()=>{
  const parent=macro('timer',[read('move')])
  const revoked={blocked:true,revoked:true,ownerId:'gone',nodeId:'move',grantId:'old'}
  const rows=automationRows([parent],{timer:revoked,deleted:revoked})
  assert.deepEqual(rows,[{...revoked,macroId:'timer',state:'revoked'}])
  assert.deepEqual(automationRows([parent],undefined),[])
})

// A package also records whether a reference was disabled in the source.
function checkBoth(items,tools,view,rows=[]){
  const preview=inspectPackage(items,tools,view)
  const run=runDependencies(items,items[0],tools,view)
  const problems=[...preview.dependencies.flatMap(d=>d.problems),...trustIssues(preview.calls,rows)]
  const issues=[...run.issues,...trustIssues(run.calls,rows)]
  assert.deepEqual(problems,issues.map(issue=>({...issue,inactive:false})))
  return {preview,issues}
}

test('导入和手动运行按同一插件、服务和工具定位受阻步骤',()=>{
  const items=[macro('root',[{kind:'group',id:'group',body:[read('measure')]}])]
  const backup={...tool,server:'lab/backup'}
  const other={id:backup.server,online:true}
  const down={...online,online:false,error:'启动失败'}
  for(const [state,tools,view] of [
    ['missing',[],{plugins:[],servers:[]}],
    ['disabled',[],{plugins:[{...plugin,enabled:false}],servers:[]}],
    ['offline',[backup],{plugins:[plugin],servers:[other,down],tools:[backup]}],
    ['unavailable',[backup],{plugins:[plugin],servers:[other,online],tools:[backup]}],
    ['unbound',[backup],{...inventory,servers:[other,online],tools:[backup,tool]}],
    ['changed',[{...tool,macroDefinition:'action-v3'}],inventory]
  ]){
    const {issues}=checkBoth(items,tools,view)
    assert.deepEqual(issues.map(i=>[i.state,i.owner,i.nodeId,i.order,i.server,i.name]),
      [[state,'root','measure','1.A1','lab/meter','read']])
    assert.ok(issues[0].issue&&issues[0].reason)
    if(state==='offline')assert.equal(issues[0].reason,down.error)
  }
})

test('插件全局禁用优先于工具禁用，缺少自动化授权范围时不引导解除全局禁用',()=>{
  const items=[macro('root',[read('measure')])]
  const blocked={...tool,blocked:true,globalDeny:true,policies:{}}
  const check=(spec,p=plugin)=>checkBoth(items,[spec],{...inventory,plugins:[p]}).issues
  const [all]=check(blocked,{...plugin,globalDeny:true})
  assert.equal(all.state,'blocked')
  assert.deepEqual(all.policy,{plugin:plugin.name})
  const [single]=check(blocked)
  assert.equal(single.state,'blocked')
  assert.deepEqual(single.policy,{tool:tool.name})
  const [scope]=check({...blocked,globalDeny:false})
  assert.equal(scope.state,'scope')
  assert.equal(scope.policy,undefined)
  assert.deepEqual(check({...tool,strict:true,approval:true}),[])
})

test('同一工具逐步核对有效、未绑定和过期的定义，复检不改写导入计划',()=>{
  const plan={items:[macro('root',[read('ok'),read('empty',{definition:undefined}),
    read('old',{definition:'action-v1'}),read('last')])]}
  const before=structuredClone(plan)
  const {preview,issues}=checkBoth(plan.items,[tool],inventory)
  assert.deepEqual(issues.map(i=>[i.nodeId,i.state]),[['empty','unbound'],['old','changed']])
  assert.equal(preview.dependencies.length,1)
  assert.deepEqual(preview.dependencies[0].changes.map(c=>[c.location,c.recorded]),
    [['步骤 2',false],['步骤 3',true]])
  const compatible={...tool,compatibleMacroDefinitions:['action-v1']}
  const again=checkBoth(plan.items,[compatible],inventory)
  assert.deepEqual(again.issues.map(i=>i.nodeId),['empty'])
  assert.equal(preview.dependencies[0].problems.length,2)
  assert.deepEqual(plan,before)
})

test('旧式内置普通步骤可缺少指纹，检测动作仍须绑定定义',()=>{
  const basic={plugin:'rmt-basic',server:'basic',rawName:'calculate',group:'basic',definition:'builtin'}
  const step={kind:'tool',id:'old',plugin:basic.plugin,server:basic.server,rawName:basic.rawName,args:{expression:'1'}}
  const items=[macro('root',[step,{...read('flow'),kind:'flow',probe:{...step},branches:{yes:[]}}])]
  const {issues}=checkBoth(items,[basic,{...tool,flow:{probe:true}}],{
    plugins:[plugin,{name:basic.plugin,bundled:true,enabled:true,servers:['basic']}],
    servers:[online,{id:'basic',online:true}]})
  assert.deepEqual(issues.map(i=>[i.nodeId,i.role,i.state]),[['flow','probe','unbound']])
})

test('嵌套同步和异步调用分别定位子宏信任，重复调用只检查一次子宏步骤',()=>{
  const items=[macro('root',[call('invoke','middle')]),macro('middle',[
    {id:'group',kind:'group',body:[call('sync','leaf'),{...call('async','leaf'),mode:'async'}]}]),
    macro('leaf',[read('old',{definition:'old'})])]
  const rows=[{id:'middle',trusted:true,needsTrust:true},{id:'leaf',trusted:false}]
  const {issues,preview}=checkBoth(items,[tool],inventory,rows)
  assert.deepEqual(issues.map(i=>[i.state,i.owner,i.order,i.nodeId]),[
    ['changed','leaf','1','old'],['trust','middle','1.A1','sync'],['trust','middle','1.A2','async']])
  assert.ok(issues.slice(1).every(i=>i.childId==='leaf'&&i.issue==='子宏待信任'))
  assert.equal(trustIssues(preview.calls,[rows[0],{id:'leaf',blocked:true}])[0].issue,'子宏已禁止')
  assert.deepEqual(trustIssues(preview.calls,[rows[0],{id:'leaf',trusted:true}]),[])
})

test('手动运行跳过停用分支、触发器和无关宏，导入仍保留这些引用',()=>{
  const root=macro('root',[{kind:'if',id:'skip',disabled:true,then:[read('off'),call('off-call','other')],else:[]},
    call('broken','absent')])
  root.triggers=[{enabled:true,node:read('monitor')}]
  const items=[root,macro('other',[read('unused')])]
  const {issues,calls}=runDependencies(items,root,[],inventory)
  assert.deepEqual(calls,[])
  assert.deepEqual(issues.map(i=>[i.nodeId,i.state]),[['broken','missingChild']])
  const preview=inspectPackage(items,[],inventory)
  assert.deepEqual(preview.dependencies[0].problems.map(p=>[p.trigger||p.nodeId,p.inactive]),
    [['触发器 1',false],['off',true],['unused',false]])
  assert.equal(preview.calls.find(c=>c.nodeId==='off-call').inactive,true)
})

test('宏动作目录读取失败时不把现有工具判为未绑定，重试后按新结果检查',()=>{
  const items=[macro('root',[read('measure')])]
  assert.equal(checkBoth(items,[],{...inventory,unverified:true}).issues[0].state,'unknown')
  assert.deepEqual(checkBoth(items,[tool],inventory).issues,[])
})

test('变量可提供窗口编号，明确的窗口选择条件才要求列举窗口',()=>{
  const key={plugin:'rmt-input',server:'input',rawName:'press_key',group:'input',definition:'key'}
  const args={window_id:{$var:'参数.窗口'}}
  const items=[macro('root',[{id:'key',kind:'tool',...key,args}])]
  const host={plugins:[{name:key.plugin,enabled:true,bundled:true,servers:['input']}],servers:[{id:'input',online:true}]}
  assert.deepEqual(checkBoth(items,[key],host).issues,[])
  args.window_id={$window:{title:'目标'}}
  const [issue]=checkBoth(items,[key],host).issues
  assert.equal(issue.name,'list_windows')
  assert.equal(issue.state,'missing')
})
