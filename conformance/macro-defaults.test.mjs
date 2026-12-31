import test from 'node:test'
import assert from 'node:assert/strict'
import {bindingKey,effective,previewDefaults,sameContract} from '../packs/macro/action-defaults.js'
const spec={plugin:'p',server:'s',rawName:'key',macroDefinition:'v1',
  macro:{inheritable:['mode','delay','backend'],actionContract:{publisher:'local.demo',id:'press',major:1}},
  parameters:{properties:{mode:{default:'front'},delay:{default:500},backend:{}}}}
const key=bindingKey(spec)
const scope=values=>({actionDefaults:{[key]:values}})
test('按项继承保留零值，预览隔离原始参数并保留旧步骤缺项',()=>{
  const old={kind:'tool',plugin:'p',server:'s',rawName:'key',definition:'v1',args:{delay:500}}
  const linked={...old,inheritFields:['mode','delay','backend']}
  const original=[old,linked]
  const m={kind:'macro',id:'a',parent:'f',steps:original,...scope({mode:'back'})}
  const f={kind:'folder',name:'组',id:'f',...scope({delay:0})}
  const draft={items:[m,f],settings:scope({backend:'virtual',delay:900})}
  assert.deepEqual(effective(draft,m,spec,'delay'),{source:'组',value:0})
  const changes=previewDefaults(draft,[spec],(nodes,f)=>nodes.forEach(f),()=>null)
  assert.equal(changes.length,3)
  assert.deepEqual(m.steps[0],old)
  assert.deepEqual(m.steps[1].args,{delay:0,mode:'back',backend:'virtual'})
  assert.deepEqual(linked.args,{delay:500})
})
test('拒绝仅同名或跨主版本的替换，缺少原提供方不借用其他默认值',()=>{
  assert.equal(sameContract(spec,{rawName:spec.rawName,macro:{}}),false)
  assert.equal(sameContract(spec,{...spec,plugin:'p2'}),true)
  assert.equal(sameContract(spec,{macro:{actionContract:{...spec.macro.actionContract,major:2}}}),false)
  for(const invalid of [{publisher:1,id:1,major:1},{publisher:' ',id:'x',major:1},{publisher:'p',id:'x',major:2**54}]){
    const bad={macro:{actionContract:invalid}}
    assert.equal(sameContract(bad,bad),false)
  }
  const draft={settings:scope({delay:0}),items:[]}
  assert.equal(effective(draft,null,{...spec,plugin:'p2'},'delay').value,500)
})

import {stepDefaults} from '../packs/macro/action-defaults.js'
import {validateArgs} from '../packs/macro/fields.js'
test('提供方切换拒绝未知设备字段和预览后变更的参数，确认才替换',t=>{
  const original=globalThis.document
  t.after(()=>{if(original)globalThis.document=original;else delete globalThis.document})
  globalThis.document={createElement:()=>({append(){}})}
  const source={...spec,macro:{actionContract:spec.macro.actionContract}}
  const node={kind:'tool',plugin:'p',server:'s',rawName:'key',definition:'v1',args:{backend:'A'}}
  const other={...source,plugin:'other',parameters:{properties:{},additionalProperties:false}}
  function preview(tools=[other]){
    let accept
    stepDefaults({node,spec:source,tools,validate:validateArgs,commit(){},
      button(role,label,click){if(role==='switch-provider')accept=click}})
    return accept
  }
  assert.equal(preview(),undefined)
  other.parameters.properties.backend={type:'string'}
  const revoked=preview()
  other.blocked=true
  revoked()
  assert.equal(node.plugin,'p','确认前撤权不能切换')
  other.blocked=false
  let entries=[other]
  const missing=preview(()=>entries)
  entries=[]
  missing()
  assert.equal(node.plugin,'p','确认前停用不能切换')
  entries=[other]
  const revised=preview(()=>entries)
  entries=[{...other,parameters:{properties:{backend:{type:'string',enum:['X']}}}}]
  revised()
  assert.equal(node.plugin,'p','确认前参数约束改变不能切换')
  const stale=preview()
  node.args.backend='B'
  stale()
  assert.equal(node.plugin,'p')
  preview()()
  assert.equal(node.plugin,'other')
  assert.equal(node.actionForm.plugin,'other')
  assert.equal(node.args.backend,'B')
})

import * as defaults from '../packs/macro/action-defaults.js'
test('移动子树只更新相关继承项，预览包括并发、间接调用方，缺少提供方不改值',()=>{
  const step={kind:'tool',plugin:'p',server:'s',rawName:'key',definition:'v1',args:{delay:500},inheritFields:['delay']}
  const old={kind:'folder',id:'old',name:'旧',maxInstances:2}
  const dest={kind:'folder',id:'dest',name:'新',maxInstances:4,...scope({delay:0})}
  const group={kind:'folder',id:'g',name:'组',parent:'old'}
  const leaf={kind:'macro',id:'a',name:'子宏',parent:'g',steps:[step]}
  const mid={kind:'macro',id:'m',name:'中间',steps:[{kind:'call',macroId:'a'}]}
  const root={kind:'macro',id:'r',name:'入口',steps:[{kind:'call',macroId:'m'}]}
  const other={...leaf,id:'else',name:'无关',parent:'dest'}
  const library={items:[old,dest,group,leaf,mid,root,other]}
  const plan=defaults.previewMove(library,group,'dest',[spec],()=>null)
  assert.equal(plan.draft.items[3].steps[0].args.delay,0)
  assert.equal(plan.draft.items[6],other)
  assert.equal(step.args.delay,500)
  assert.equal(group.parent,'old')
  assert.match(plan.changes.join(' '),/并发.*2.*4/)
  assert.match(plan.changes.join(' '),/入口/)
  assert.throws(()=>defaults.previewMove(library,old,'g',[spec],()=>null))
  const missing=defaults.previewMove(library,group,'dest',[],()=>null)
  assert.equal(missing.draft.items[3].steps[0].args.delay,500)
  assert.match(missing.changes.join(' '),/未核验/)
})

import {exportAction,importAction} from '../packs/macro/action-compose.js'
import {exportPackage,importPackage} from '../packs/macro/package-graph.js'
test('动作包和宏包默认固定已保存值，选择跟随后按目标重算，旧包不推断继承',()=>{
  const step={kind:'tool',id:'key',plugin:'p',server:'s',rawName:'key',definition:'v1',args:{delay:500},inheritFields:['delay']}
  const item={id:'m',kind:'macro',name:'按键',parent:null,steps:[step],action:{enabled:true,inputs:[]}}
  let index=0
  const uuid=()=>'new'+(++index)
  for(const [pack,open] of [[exportAction,importAction],[exportPackage,importPackage]]){
    const frozen=pack({item,items:[item]})
    assert.equal(frozen.items[0].steps[0].inheritFields,undefined)
    const data=pack({item,items:[item],follow:true})
    assert.deepEqual(data.items[0].steps[0].inheritFields,['delay'])
    const plan=open({data,items:[],uuid})
    const changes=defaults.previewImport(plan,scope({delay:0}),[spec],()=>null)
    assert.equal(plan.root.steps[0].args.delay,0)
    assert.match(changes.join(' '),/500.*0/)
    assert.equal(step.args.delay,500)
    const old=open({data:frozen,items:[],uuid})
    assert.deepEqual(defaults.previewImport(old,scope({delay:0}),[spec],()=>null),[])
    assert.equal(old.root.steps[0].args.delay,500)
    const unknown=open({data,items:[],uuid})
    assert.match(defaults.previewImport(unknown,{},[],()=>null).join(' '),/未核验/)
    assert.equal(unknown.root.steps[0].args.delay,500)
    data.items[0].steps[0].inheritFields=['__proto__']
    assert.throws(()=>open({data,items:[],uuid}))
  }
})

test('随包预设在触发器和子调用中共同引用，导入时不恢复启用状态',()=>{
  const target={id:'a',kind:'macro',name:'方法',parent:null,steps:[{kind:'return',id:'ret',value:1}],
    action:{enabled:true,inputs:[],presets:[{id:'p',name:'命名',args:{}}]},
    triggers:[{id:'t',kind:'startup',enabled:true,args:{},linkedPresetId:'p'}]}
  const caller={id:'b',kind:'macro',name:'调用',parent:null,steps:[{kind:'call',id:'step',macroId:'a',args:{},linkedPresetId:'p'}]}
  const data=exportPackage({items:[target,caller]})
  let index=0
  const plan=importPackage({data,items:[],uuid:()=>'new'+(++index)})
  const t=plan.items.find(i=>i.name==='方法')
  assert.equal(t.triggers[0].enabled,false)
  assert.equal(t.triggers[0].linkedPresetId,t.action.presets[0].id)
  assert.equal(plan.items.find(i=>i.name==='调用').steps[0].linkedPresetId,t.action.presets[0].id)
})
test('导入目标提供方在预览后被撤下，确认失效',()=>{
  const step={kind:'tool',id:'n',plugin:'p',server:'s',rawName:'key',definition:'v1',inheritFields:['delay'],args:{delay:500}}
  const plan={items:[{kind:'macro',id:'m',name:'方法',steps:[step]}]}
  let tools=[spec]
  const review=defaults.reviewImport(plan,scope({delay:0}),()=>tools,()=>null)
  review.verify()
  tools=[]
  assert.throws(()=>review.verify(),/重新导入/)
})
