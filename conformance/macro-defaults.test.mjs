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
  function preview(){
    let accept
    stepDefaults({node,spec:source,tools:[other],validate:validateArgs,commit(){},
      button(role,label,click){if(role==='switch-provider')accept=click}})
    return accept
  }
  assert.equal(preview(),undefined)
  other.parameters.properties.backend={type:'string'}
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
