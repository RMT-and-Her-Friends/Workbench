import test from 'node:test'
import assert from 'node:assert/strict'
import {currentDefinition,offerDefinition,sameDefinition,savedDefinition} from '../../packs/macro/tool-definition.js'
import {reviewContext,planReview} from '../../packs/macro/assist-plan.js'
import {convertSteps} from '../../packs/macro/legacy-steps.js'
import {candidates,materialize} from '../../packs/macro/organize-rules.js'
import {inspectPackage} from '../../packs/macro/package-resources.js'
import {backgroundVariant} from '../../packs/macro/playback.js'
import {targetIssue} from '../../packs/macro/target.js'
import {definitionMigration} from '../../packs/macro/definition-migration.js'
import {failureIssue,failureSummary} from '../../packs/macro/failure.js'

const tool=(server,rawName)=>({
  plugin:'rmt-'+server,server,rawName,definition:'full-'+rawName,macroDefinition:'v2:'+rawName,
  macro:{macro:true},parameters:{properties:{}}
})
const wait=tool('basic','wait')
const prior={...wait,previousDefinition:'old',additionalPrevious:['older'],previousFields:['ms']}
let serial=0
const uuid=()=>String(++serial)

test('failure review shows affected writes without migrating old ignore or changing user data',()=>{
  const node=(spec,failure)=>({kind:'tool',...spec,definition:spec.macroDefinition,args:{},failure})
  const write=tool('sample','append'), read={...wait,readOnly:true}
  const first=node(write,{ignore:true}), second=node(write,{retries:2,delayMs:15})
  const optIn=node(write,{continueOnUnknown:true})
  const items=[{kind:'macro',steps:[{kind:'group',body:[
    first,second,optIn,node(read,{ignore:true}),{kind:'variable',value:structuredClone(first)}
  ]}]}]
  const before=structuredClone(items)
  const plan=definitionMigration(items,[write,read])
  assert.deepEqual(plan.failures.map(row=>row.step),[first,second])
  assert.match(plan.failures[0].reason,/未知/)
  assert.match(plan.failures[1].reason,/派发/)
  assert.equal(definitionMigration(items,[write,read],'other').failures.length,0)
  assert.deepEqual(items,before)
  assert.equal(failureIssue(optIn.failure,false),'')
  assert.match(failureSummary(optIn.failure),/未知/)
  assert.ok(failureIssue({continueOnUnknown:'false'},false))
})

test('migration is explicit, covers nested uses and skips ambiguous or unverified bindings',()=>{
  const node=(definition=wait.definition,args={ms:3})=>({kind:'tool',plugin:wait.plugin,server:wait.server,rawName:wait.rawName,definition,args})
  const flow={...tool('basic','repeat'),flow:{branches:{body:'循环'}}}
  const raw={...node(),kind:'flow',definition:flow.definition,rawName:flow.rawName,
    branches:{body:[{...node('old'),disabled:true},node('old',{ms:1,extra:true})]},probe:node()}
  const target={kind:'target',locators:[{...node(),type:'plugin'},{...node('old'),type:'plugin'}]}
  const literal={kind:'variable',value:node()}
  const items=[{kind:'macro',triggers:[{enabled:false,node:node()}],steps:[
    {kind:'group',body:[raw,target]},literal,node('unknown'),node(''),node(wait.macroDefinition)
  ]}]
  const original=structuredClone(items)
  const plan=definitionMigration(items,[prior,flow])
  assert.equal(plan.changes.length,5)
  assert.equal(plan.issues.length,4)
  assert.deepEqual(items,original)
  assert.equal(definitionMigration(items,[prior,prior]).changes.length,0)
  assert.equal(definitionMigration(items,[{...prior,blocked:true}]).changes.length,0)
  plan.apply()
  assert.equal(items[0].triggers[0].node.definition,wait.macroDefinition)
  assert.equal(items[0].triggers[0].enabled,false)
  assert.equal(raw.definition,flow.macroDefinition)
  assert.equal(raw.probe.definition,wait.macroDefinition)
  assert.equal(raw.branches.body[0].definition,wait.macroDefinition)
  assert.equal(raw.branches.body[1].definition,'old')
  assert.equal(target.locators[0].definition,wait.macroDefinition)
  assert.equal(target.locators[1].definition,'old')
  assert.equal(literal.value.definition,wait.definition)
  assert.equal(definitionMigration(items,[prior,flow]).changes.length,0)
})

test('saved contracts survive changed display fingerprints without replacing permission data',()=>{
  const original=Object.freeze({...wait,title:'等待'})
  const saved={definition:savedDefinition(original)}
  assert.equal(saved.definition,'v2:wait')
  const renamed={...original,title:'延时',definition:'new-full'}
  assert.equal(currentDefinition(saved,renamed),true)
  assert.equal(currentDefinition({definition:original.definition},renamed),false)
  assert.equal(currentDefinition(saved,{...renamed,macroDefinition:'v2:new'}),false)
  assert.equal(currentDefinition({definition:'new-full'},renamed),true)
  const upgraded={...renamed,legacyDefinition:'old-v1',readOnly:true,localOnly:true}
  assert.equal(currentDefinition({definition:'old-v1'},upgraded),true)
  assert.equal(savedDefinition(upgraded),'v2:wait')
  for(const macroDefinition of [null,undefined,'']){
    const legacy={...original,macroDefinition}
    assert.equal(savedDefinition(legacy),'full-wait')
    assert.equal(currentDefinition({definition:macroDefinition},legacy),false)
  }
})

test('migration and execution reject ambiguous v1 writes and accept verified local reads',()=>{
  const tool={...wait,group:'external',legacyDefinition:'same-v1',localOnly:true,readOnly:false}
  const node={kind:'tool',plugin:wait.plugin,server:wait.server,rawName:wait.rawName,definition:'same-v1',args:{}}
  const items=[{kind:'macro',steps:[node]}]
  for(const spec of [tool,{...tool,readOnly:true,localOnly:false},{...tool,previousDefinition:'old'}]){
    assert.equal(sameDefinition(node,spec),false)
    assert.equal(offerDefinition(node,spec),true)
    const plan=definitionMigration(items,[spec])
    assert.equal(plan.changes.length,0)
    assert.equal(plan.issues.length,1)
  }
  for(const spec of [{...tool,readOnly:true},{...tool,group:'files',previousDefinition:'old'}]){
    assert.equal(sameDefinition(node,spec),true)
    assert.equal(definitionMigration(items,[spec]).changes.length,1)
  }
})

test('external polling rules cannot silently adopt a new condition via v1 or an approval',()=>{
  const spec={...wait,group:'external',readOnly:true,localOnly:true,legacyDefinition:'v1:probe',
    macro:{macro:true,trigger:{mode:'poll'},condition:{field:'found',equals:false}}}
  const node={kind:'tool',plugin:spec.plugin,server:spec.server,rawName:spec.rawName,args:{}}
  const items=[{kind:'macro',steps:[],triggers:[{kind:'poll',node,enabled:true}]}]
  for(const definition of [spec.legacyDefinition,spec.definition,'v2:previous-condition']){
    node.definition=definition
    assert.equal(offerDefinition(node,spec),true)
    assert.equal(inspectPackage(items,[spec]).dependencies[0].issue,'定义已变更')
    const plan=definitionMigration(items,[spec])
    assert.equal(plan.issues.length,1)
    assert.equal(plan.changes.length,0)
    plan.apply()
    assert.equal(node.definition,definition)
  }
  node.definition=savedDefinition(spec)
  assert.equal(offerDefinition(node,spec),false)
  assert.deepEqual(definitionMigration(items,[spec]).issues,[])
  assert.equal(inspectPackage(items,[spec]).dependencies[0].issue,'')
})

test('both empty v2 hint encodings survive visibility changes without accepting a changed contract',()=>{
  const spec={...wait,equivalentMacroDefinition:'v2:no-picker'}
  const node={kind:'tool',plugin:wait.plugin,server:wait.server,rawName:wait.rawName,definition:'v2:no-picker',args:{}}
  const items=[{kind:'macro',steps:[node]}]
  for(const tool of [spec,{...spec,macro:undefined}]){
    assert.equal(currentDefinition(node,tool),true)
    assert.equal(offerDefinition(node,tool),false)
    const plan=definitionMigration(items,[tool])
    assert.equal(plan.changes.length,1)
    assert.equal(plan.changes[0].next,wait.macroDefinition)
  }
  assert.equal(currentDefinition(node,{...wait,macroDefinition:'v2:changed'}),false)
})

test('only audited aliases accept legacy arguments and none opt in to new fields',()=>{
  for(const definition of ['old','older',undefined,null]){
    const node={definition,args:{ms:10}}
    assert.equal(currentDefinition(node,prior),false)
    assert.equal(sameDefinition(node,prior),true)
    assert.equal(offerDefinition(node,prior),true)
    for(const args of [{ms:10,extra:1},{desktop:false}]){
      assert.equal(sameDefinition({definition,args},prior),false)
    }
  }
  const alias={...prior,previousFields:undefined}
  assert.equal(sameDefinition({args:{}},alias),false)
  assert.equal(sameDefinition({definition:'old',args:{desktop:false}},alias),false)
  assert.equal(offerDefinition({definition:'old',args:{}},alias),false)
  assert.equal(sameDefinition({definition:'unknown',args:{}},prior),false)
  for(const definition of [prior.definition,prior.macroDefinition]){
    const node={definition,args:{desktop:true,extra:1}}
    assert.equal(sameDefinition(node,prior),true)
    assert.equal(offerDefinition(node,prior),false)
  }
})

test('external actions without a fingerprint require manual review in packages and migration',()=>{
  const spec={...wait,group:'external'}
  const step={kind:'tool',plugin:spec.plugin,server:spec.server,rawName:spec.rawName,args:{}}
  const items=[{kind:'macro',steps:[step]}]
  for(const d of [undefined,null,'']){
    step.definition=d
    assert.equal(sameDefinition(step,spec),false)
    assert.equal(offerDefinition(step,spec),true)
    assert.equal(inspectPackage(items,[spec]).dependencies[0].issue,'工具未绑定')
    assert.equal(definitionMigration(items,[spec]).issues[0].reason,'未记录原定义')
  }
  delete step.definition
  assert.equal(inspectPackage(items,[wait]).dependencies[0].issue,'')
  step.definition=spec.macroDefinition
  assert.equal(inspectPackage(items,[spec]).dependencies[0].issue,'')
})

test('plugin locators require a current definition even in packages with compatible steps',()=>{
  const spec={...prior,group:'external',readOnly:true,localOnly:true,macro:{locator:{space:'screen'}}}
  const locator={type:'plugin',plugin:spec.plugin,server:spec.server,rawName:spec.rawName,args:{}}
  const step={kind:'tool',plugin:spec.plugin,server:spec.server,rawName:spec.rawName,args:{},definition:'old'}
  const target={kind:'target',scope:'desktop',locators:[locator]}
  const inspect=steps=>inspectPackage([{kind:'macro',steps}],[spec]).dependencies[0].issue
  assert.equal(inspect([step]),'')
  assert.equal(inspect([{...step,definition:undefined,args:{extra:1}}]),'工具未绑定')
  locator.definition=spec.macroDefinition
  assert.equal(targetIssue(target,[spec]),'')
  assert.equal(inspect([target,step]),'')
  for(const definition of [spec.definition,'old',undefined]){
    locator.definition=definition
    assert.match(targetIssue(target,[spec]),/定义已变更/)
    assert.equal(inspect([step,target]),definition?'定义已变更':'工具未绑定')
  }
})

test('local conversion and reviewed drafts bind tools and nested flows from the host catalog',()=>{
  const loop={...tool('basic','repeat_count'),flow:{branches:{body:'执行'}}}
  const tools=[wait,loop]
  const row={key:'Normal.Module1.Macro1',source:'间隔_100',meta:{LoopCount:2}}
  const [converted]=convertSteps(row,{files:{},tools,uuid}).steps
  const item={kind:'macro',steps:[]}
  const review=reviewContext({mode:'draft',item,tools,instruction:'草稿'})
  assert.doesNotMatch(JSON.stringify(review.context),/v2:|full-/)
  const display=(t,id)=>({id,kind:t.flow?'flow':'tool',plugin:t.plugin,server:t.server,rawName:t.rawName,
    definition:t.macroDefinition,args:{}})
  const child=display(wait,'child')
  const parent={...display(loop,'loop'),branches:{body:[child]}}
  const plan=append=>planReview(review,{append},()=>'')
  assert.throws(()=>plan([{...child,macroDefinition:'v2:fake'}]))
  assert.throws(()=>plan([{...child,definition:'v2:fake'}]))
  plan([parent]).apply(item)
  for(const node of [converted,item.steps[0]]){
    assert.equal(node.definition,loop.macroDefinition)
    assert.equal(node.branches.body[0].definition,wait.macroDefinition)
    assert.ok(!Object.hasOwn(node,'macroDefinition'))
  }
})

test('recording rewrites accept both current fingerprints and stamp new playback and gap actions',()=>{
  const key={...tool('input','press_key'),parameters:{properties:{
    mode:{enum:['background']},backend:{enum:['window_message']}
  }}}
  const tools=[wait,key]
  const args={window_id:{$window:{process:'edit.exe',titleContains:'草稿'}},key:'A'}
  const rows=[key.definition,key.macroDefinition].map((definition,index)=>({
    source:'input',index,gapMs:100,variants:[],
    step:{kind:'tool',plugin:key.plugin,server:key.server,rawName:key.rawName,definition,args}
  }))
  assert.equal(candidates(rows,tools)[0].kind,'key')
  assert.equal(materialize(rows,[],tools,uuid)[1].definition,wait.macroDefinition)
  for(const row of rows)assert.equal(backgroundVariant(row,tools).step.definition,key.macroDefinition)
  rows[1].step.definition='v2:other'
  assert.deepEqual(candidates(rows,tools),[])
  assert.equal(backgroundVariant(rows[1],tools),undefined)
})

test('observed compatible definitions survive presentation updates without accepting new semantics',()=>{
  const spec={...wait,group:'external',compatibleMacroDefinitions:['before']}
  const node={kind:'tool',plugin:wait.plugin,server:wait.server,rawName:wait.rawName,definition:'before',args:{}}
  assert.equal(currentDefinition(node,spec),true)
  assert.equal(currentDefinition(node,{...spec,macro:{refreshWindows:true}}),false)
  assert.equal(currentDefinition(node,{...spec,compatibleMacroDefinitions:[]}),false)
  const plan=definitionMigration([{kind:'macro',steps:[node]}],[spec])
  assert.equal(plan.issues.length,0)
  assert.equal(plan.changes.length,1)
})

import * as definitions from '../../packs/macro/tool-definition.js'
import {portableSteps} from '../../packs/macro/action-compose.js'
test('提供方移除后动作包保留声明字段与原定义身份',()=>{
  const spec={plugin:'one',server:'s',rawName:'type',macroDefinition:'d',
    macro:{actionContract:{publisher:'org',id:'type',major:1}},
    parameters:{required:['text'],properties:{text:{type:'string'},delay:{type:'integer',minimum:0}}}}
  const node={id:'n',kind:'tool',plugin:'one',server:'s',rawName:'type',definition:'d',args:{text:'a'}}
  definitions.captureForm(node,spec)
  assert.ok(node.actionForm)
  const [copy]=portableSteps([node],()=>{},id=>id)
  assert.equal(copy.actionForm.parameters.properties.delay.minimum,0)
  assert.deepEqual(copy.actionForm.parameters.required,['text'])
  assert.equal(copy.actionForm.macro.actionContract.publisher,'org')
  assert.equal(definitions.offlineForm({...copy,plugin:'two'}),null)
  assert.equal(definitions.offlineForm({...copy,definition:'old'}),null)
  const old={...copy,definition:'old'}
  delete old.actionForm
  definitions.captureForm(old,spec)
  assert.equal(old.actionForm,undefined)
  assert.equal(definitions.sameDefinition(copy,{...spec,macroDefinition:'new',definition:'new'}),false)
})

test('勾选迁移与按差异撤销保留后来无关的修改',async()=>{
  const {undoMigration}=await import('../../packs/macro/definition-migration.js')
  const items=['one','two','three'].map(id=>({id,kind:'macro',steps:[{
    id:'step',kind:'tool',plugin:wait.plugin,server:wait.server,rawName:wait.rawName,definition:wait.definition,args:{ms:3}
  }]}))
  const plan=definitionMigration(items,[prior])
  const saved=plan.apply(new Set([0,2]))
  assert.deepEqual(items.map(m=>m.steps[0].definition),[wait.macroDefinition,wait.definition,wait.macroDefinition])
  items[0].steps[0].args.ms=7
  items[2].name='后来改名'
  items.reverse()
  const undo=undoMigration(items,saved)
  assert.equal(undo.changes.length,1)
  assert.equal(undo.conflicts.length,1)
  undo.apply()
  assert.equal(items[0].steps[0].definition,wait.definition)
  assert.equal(items[0].name,'后来改名')
  assert.equal(items[2].steps[0].args.ms,7)
  assert.equal(items[2].steps[0].definition,wait.macroDefinition)
})
