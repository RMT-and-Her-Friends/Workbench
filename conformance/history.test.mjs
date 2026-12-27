import test from 'node:test'
import assert from 'node:assert/strict'
import {stepHistory} from '../ui/macro/history.js'
import {expansionHistory} from '../ui/macro/expand.js'

const variable=(id,value=1)=>({kind:'variable',scope:'macro',op:'set',name:'数量',id,value})
const macro=(id,...steps)=>({id,kind:'macro',name:id,parent:null,steps})
const call=id=>({id:'invoke',kind:'call',args:{},macroId:id})
const idle=()=>false

test('undo nested edits and moves with stable objects, IDs, drafts, probes and untouched metadata',()=>{
  const n=variable('value')
  const loop={kind:'flow',id:'loop',probe:{id:'probe',args:{}},branches:{first:[n],second:[]}}
  const choice={kind:'if',id:'if',left:'x',then:[loop],else:[]}
  const item=macro('one',{kind:'try',id:'guard',body:[choice],catch:[],finally:[]})
  const h=stepHistory(),before=structuredClone(item.steps)
  h.watch(item)
  loop.branches.second.push(loop.branches.first.pop())
  h.record(item)
  const moved=structuredClone(item.steps)
  n.drafts={value:'1e'}
  n.disabled=true
  n.breakpoint=true
  loop.probe.args={value:{$var:'参数.数量'}}
  choice.right=[1,null,true]
  h.record(item)
  const edited=structuredClone(item.steps)
  item.name='新名称'
  item.triggers=[{enabled:true,id:'test'}]
  h.move(item,'undo')
  assert.equal(n.disabled,undefined)
  assert.deepEqual(item.steps,moved)
  h.move(item,'undo')
  assert.deepEqual(item.steps,before)
  assert.equal(loop.branches.first[0],n)
  assert.equal(h.can(item,'undo'),false)
  h.move(item,'redo')
  h.move(item,'redo')
  assert.equal(loop.branches.second[0],n)
  assert.deepEqual(item.steps,edited)
  assert.equal(item.name,'新名称')
  assert.equal(item.triggers[0].id,'test')
})

test('typing coalesces by field session, native reversal cancels the edit and new edits discard redo',()=>{
  const item=macro('one',variable('n')),other=macro('two')
  const h=stepHistory(),group={}
  h.watch(item)
  h.watch(other)
  for(const value of [12,123,1]){
    item.steps[0].value=value
    h.record(item,{group})
  }
  assert.equal(h.can(item,'undo'),false)
  for(const value of [12,123]){
    item.steps[0].value=value
    h.record(item,{group})
  }
  h.watch(item)
  other.steps.push(variable('p'))
  h.record(other)
  item.steps[0].value=9
  h.record(item,{group:{}})
  h.move(item,'undo')
  assert.equal(item.steps[0].value,123)
  h.move(item,'undo')
  assert.equal(item.steps[0].value,1)
  h.record(item)
  assert.ok(h.can(item,'redo'))
  item.steps[0].value=2
  h.record(item)
  assert.equal(h.can(item,'redo'),false)
  assert.ok(h.can(other,'undo'))
  assert.equal(other.steps.length,1)
})

test('replaying expansion retains its per-step undo and does not write into the source',()=>{
  const h=stepHistory(),expand=expansionHistory()
  const src=macro('child',variable('x')),original=call(src.id),item=macro('one',original)
  h.watch(item)
  const block=expand.expand(item.steps,original,src,()=> 'new')
  h.record(item)
  block.body[0].value=5
  h.record(item)
  h.move(item,'undo')
  h.move(item,'undo')
  assert.equal(item.steps[0],original)
  h.move(item,'redo')
  assert.equal(expand.undoFor(item.steps,block).edited(),false)
  h.move(item,'redo')
  assert.equal(expand.undoFor(item.steps,block).edited(),true)
  assert.equal(block.body[0].value,5)
  assert.equal(src.steps[0].value,1)
  assert.ok(expand.undoFor(item.steps,block).restore())
  h.record(item)
  h.move(item,'undo')
  assert.ok(expand.undoFor(item.steps,block).restore())
})

for(const why of ['unused','renamed','edited','running','referenced']){
  test('undo and redo extraction when action is '+why,()=>{
    const h=stepHistory(),item=macro('one',variable('n')),created=macro('action',variable('n'))
    const items=[item,created]
    h.watch(item)
    item.steps.splice(0,1,call(created.id))
    h.record(item,{created})
    if(why==='renamed')created.name='新的名字'
    if(why==='edited')created.steps[0].value=9
    if(why==='referenced')items.push(macro('two',{kind:'inline',body:[call(created.id)]}))
    const after=structuredClone(items)
    const result=h.move(item,'undo',items,()=>why==='running')
    assert.deepEqual(item.steps,[variable('n')])
    assert.equal(items.includes(created),why!=='unused')
    assert.equal(result.kept,why==='unused'?undefined:created)
    h.move(item,'redo',items,idle)
    assert.deepEqual(items,after)
    h.move(item,'undo',items,()=>why==='running')
    assert.equal(items.includes(created),why!=='unused')
  })
}

test('undoing extraction does not break a pending redo in another macro',()=>{
  const h=stepHistory(),a=macro('one',variable('x')),b=macro('two'),created=macro('action',variable('x'))
  const items=[a,b,created]
  h.watch(a)
  h.watch(b)
  a.steps=[call(created.id)]
  h.record(a,{created})
  b.steps=[{kind:'inline',id:'copy',body:[call(created.id)]}]
  h.record(b)
  h.move(b,'undo')
  assert.equal(h.move(a,'undo',items,idle).kept,created)
  h.move(b,'redo')
  assert.equal(items.find(m=>m.id===b.steps[0].body[0].macroId),created)
})

test('binding migrations only invalidate histories with rewritten steps',()=>{
  const h=stepHistory(),item=macro('caller',call('target'))
  h.watch(item)
  item.steps[0].disabled=true
  h.record(item)
  h.synchronize(item)
  assert.ok(h.can(item,'undo'))
  item.steps[0].args={新名称:1}
  h.synchronize(item)
  assert.ok(!h.can(item,'undo'))
  item.steps[0].disabled=false
  h.record(item)
  h.move(item,'undo')
  assert.deepEqual(item.steps[0].args,{新名称:1})
})

test('history stays bounded per macro and repeated undo at the limit is harmless',()=>{
  const h=stepHistory(),item=macro('one',variable('step',0))
  h.watch(item)
  for(let i=1;i<=105;i++){
    item.steps[0].value=i
    h.record(item)
  }
  while(h.can(item,'undo'))h.move(item,'undo')
  assert.equal(h.move(item,'undo'),undefined)
  assert.equal(item.steps[0].value,5)
  while(h.can(item,'redo'))h.move(item,'redo')
  assert.equal(item.steps[0].value,105)
})
