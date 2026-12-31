import test from 'node:test'
import assert from 'node:assert/strict'
import {expandCall,expansionHistory} from '../../packs/macro/expand.js'

let sequence=0
const uuid=()=>'new'+(++sequence)
const ref=$var=>({$var})
const source=(steps,inputs=[])=>({kind:'macro',id:'m',name:'原动作',steps,action:{enabled:true,inputs}})
const call={kind:'call',id:'c',macroId:'m',args:{}}
const tool=(id,args={})=>({kind:'tool',id,plugin:'rmt-basic',server:'basic',rawName:'calculate',args})
const price=source([tool('a',{expression:ref('参数.算式')}),tool('b',{data:[ref('参数.对象'),'参数.算式']})],
  [{name:'算式',type:'text',default:'6 * 7'},{name:'对象',type:'json',default:{n:1}}])

test('flatten applies fixed arguments and defaults without touching source or literal text',()=>{
  const original=structuredClone(price)
  const [a,b]=expandCall({...call,args:{算式:null}},price,uuid)
  assert.deepEqual(a,tool(a.id,{expression:'6 * 7'}))
  assert.deepEqual(b,tool(b.id,{data:[{n:1},'参数.算式']}))
  assert.equal(new Set([a.id,b.id,'a','b']).size,4)
  b.args.data[0].n=2
  assert.deepEqual(price,original)
  const override=expandCall({...call,args:{算式:'4',对象:null}},price,uuid)
  assert.equal(override[0].args.expression,'4')
  assert.equal(override[1].args.data[0],null)
})

test('expansion visits only single-key bindings and defers all writes until they can all flatten',()=>{
  const data={$var:'宏.普通文本',nested:[ref('参数.对象')]}
  const src=source([tool('a',{data})],price.action.inputs)
  assert.deepEqual(expandCall(call,src,uuid)[0].args.data,{$var:'宏.普通文本',nested:[{n:1}]})
  data.nested.push(ref('局部.金额'))
  const [block]=expandCall(call,src,uuid)
  assert.equal(block.kind,'inline')
  assert.deepEqual(block.body[0].args.data,data)
})

test('live arguments, outputs, breakpoints and asynchronous calls keep their own boundary',()=>{
  for(const flags of [{args:{算式:ref('宏.金额')}},{breakpoint:true},{note:'调用备注'},{disabled:true},{saveAs:'结果'},
    {mode:'async',detached:true,saveAs:'任务'},{args:{额外:[ref('值')]}}]){
    const [block]=expandCall({...call,...flags},price,uuid)
    assert.equal(block.kind,'inline')
    assert.equal(block.id,call.id)
    assert.ok(!Object.hasOwn(block,'macroId'))
    for(const [key,value] of Object.entries(flags))assert.deepEqual(block[key],value)
    assert.deepEqual(block.body[0].args,price.steps[0].args)
    block.action.inputs[0].default='changed'
    assert.equal(price.action.inputs[0].default,'6 * 7')
  }
  const output=structuredClone(price)
  output.action.output='宏.金额'
  assert.equal(expandCall(call,output,uuid)[0].kind,'inline')
  const mixed=source([tool('a',{x:ref('参数.x')}),tool('b',{y:ref('宏.x')})])
  const [group]=expandCall({...call,args:{x:1}},mixed,uuid)
  assert.deepEqual(group.body[0].args.x,ref('参数.x'))
})

test('an expanded async task owns the target run limit, including an explicit zero',()=>{
  const invoke={...call,mode:'async',detached:true}
  for(const maxRunSeconds of [0,17,604800]){
    const src={...price,maxRunSeconds}
    const [block]=expandCall(invoke,src,uuid)
    src.maxRunSeconds=3
    assert.equal(block.maxRunSeconds,maxRunSeconds)
  }
  assert.ok(!Object.hasOwn(expandCall(invoke,price,uuid)[0],'maxRunSeconds'))
  assert.throws(()=>expandCall(invoke,{...price,maxRunSeconds:604801},uuid),/最长运行时间/)
})

test('simple grouped steps keep their annotations and receive fresh IDs and fixed arguments',()=>{
  const src=source([{kind:'group',id:'g',title:'分组',collapsed:true,note:'组说明',body:[
    {kind:'comment',id:'c1',note:'参数.算式'},{...price.steps[0],note:'工具说明'},
  ]}],price.action.inputs)
  const [group]=expandCall(call,src,uuid)
  assert.equal(group.kind,'group')
  assert.equal(group.collapsed,true)
  const [comment,tool]=group.body
  assert.deepEqual([group.note,comment.note,tool.note],['组说明','参数.算式','工具说明'])
  assert.deepEqual(tool.args,{expression:'6 * 7'})
  assert.equal(new Set([group.id,comment.id,tool.id,'g','c1','a']).size,6)
  const [block]=expandCall({...call,note:'调用说明'},src,uuid)
  assert.equal(block.note,'调用说明')
  assert.equal(block.body[0].note,'组说明')
  assert.deepEqual(block.body[0].body[1].args,{expression:ref('参数.算式')})
})

test('fresh IDs cover nested control flow, probes and inline bodies without following calls',()=>{
  const nested={id:'inner',kind:'inline',args:{},title:'子组',body:[{id:'ret',kind:'return',value:ref('宏.金额')}]}
  const flow={id:'loop',kind:'flow',args:{},probe:tool('probe'),branches:{body:[nested]}}
  const branch={id:'if',kind:'if',then:[flow],else:[{...call,macroId:'other'}]}
  const src=source([{id:'try',kind:'try',body:[branch],catch:[tool('catch')],finally:[tool('end')]}])
  const [group]=expandCall(call,src,uuid)
  const t=group.body[0],i=t.body[0],f=i.then[0],n=f.branches.body[0]
  const ids=[t,i,f,f.probe,n,n.body[0],i.else[0],t.catch[0],t.finally[0]].map(x=>x.id)
  assert.ok(ids.every(id=>id.startsWith('new')))
  assert.equal(new Set(ids).size,ids.length)
  assert.equal(i.else[0].macroId,'other')
  assert.equal(n.body[0].kind,'return')
  assert.equal(nested.body[0].id,'ret')
})

test('undo follows intact copies, detects edits and never removes unrelated steps',()=>{
  const h=expansionHistory(),other=tool('o'),list=[call,other]
  const first=h.expand(list,call,price,uuid)
  const undo=h.undoFor(list,first)
  assert.equal(undo.edited(),false)
  list[1].args.data[0]=42
  assert.equal(undo.edited(),true)
  list.splice(1,0,list.pop())
  assert.equal(h.undoFor(list,first),undefined)
  assert.equal(undo.restore(),false)
  list.unshift(...list.splice(1,1))
  assert.ok(undo.restore())
  assert.deepEqual(list,[other,call])
  assert.equal(h.undoFor(list,first),undefined)
  assert.equal(undo.restore(),false)
})

test('invalid expansion leaves the original call untouched',()=>{
  const list=[call],h=expansionHistory()
  for(const src of [undefined,source([]),{...price,id:'different'},{...price,action:{}}]){
    assert.throws(()=>h.expand(list,call,src,uuid))
    assert.deepEqual(list,[call])
  }
})

test('展开关联预设保留原值，同名重建不能代替失效预设',()=>{
  const origin=structuredClone(price)
  origin.action.presets=[{id:'old',name:'计算',args:{算式:'3+4'}}]
  const linked={...call,linkedPresetId:'old'}
  const [node]=expandCall(linked,origin,uuid)
  origin.action.presets[0].id='next'
  assert.throws(()=>expandCall(linked,origin,uuid),/关联预设/)
  assert.equal(node.kind,'inline')
  assert.equal(node.action.presets[0].args.算式,'3+4')
  assert.equal(node.linkedPresetId,'old')
})

test('默认展开固定原有效值，显式跟随后才保留继承，字面量不变',()=>{
  const one={...tool('one',{mode:'旧值',data:{inheritFields:['x']}}),inheritFields:['mode']}
  const src=source([{kind:'group',id:'g',body:[one]}])
  const [group]=expandCall(call,src,uuid)
  assert.equal(group.body[0].inheritFields,undefined)
  assert.deepEqual(group.body[0].args,one.args)
  assert.deepEqual(expandCall(call,src,uuid,{follow:true})[0].body[0].inheritFields,['mode'])
  assert.deepEqual(one.inheritFields,['mode'])
})
