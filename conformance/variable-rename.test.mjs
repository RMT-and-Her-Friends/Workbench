import test from 'node:test'
import assert from 'node:assert/strict'
import {variableLinks} from '../ui/macro/variable-links.js'
import {prepareRename} from '../ui/macro/variable-rename.js'
import {stepHistory} from '../ui/macro/history.js'

const macro=(id,...steps)=>({id,kind:'macro',name:id,steps})
const set=(scope,name)=>({id:'set',kind:'variable',scope,name,op:'set',value:1})
const read=path=>({id:'read',kind:'return',value:{$var:path}})
function setup(){
  const a=macro('a',set('shared','订单'))
  const b=macro('b',read('共享.订单.编号'))
  const other=macro('other')
  const library={items:[a,b,other]}
  const h=stepHistory()
  for(const item of library.items)h.watch(item)
  const {key}=variableLinks(library.items)[0]
  const change={scope:'shared',key,from:'订单',to:'商品',token:{version:7}}
  function commit(plan,direction){
    plan.apply()
    h.commitLinked(change,direction)
  }
  return {a,b,other,library,h,change,commit}
}

test('a failed write does not mutate the library or advance history; a cross-macro rename moves both stacks',()=>{
  const {a,b,library,h,change,commit}=setup(),original=structuredClone(library)
  const first=a.steps[0],last=b.steps[0]
  const plan=prepareRename(library,a,change)
  assert.deepEqual(plan.renameShared,{from:'订单',to:'商品',expectedVersion:7})
  assert.deepEqual(library,original)
  assert.equal(h.can(a,'undo'),false)
  assert.equal(plan.draft.items[1].steps[0].value.$var,'共享.商品.编号')
  commit(plan)
  assert.equal(first.name,'商品')
  assert.equal(last.value.$var,'共享.商品.编号')
  assert.equal(h.linkedAt(b,'undo',library.items),change)
  assert.equal(h.move(a,'undo',library.items),undefined)
  change.token.version=8
  const undo=prepareRename(library,b,change,'undo')
  assert.deepEqual(undo.renameShared,{from:'商品',to:'订单',expectedVersion:8})
  commit(undo,'undo')
  assert.deepEqual(library,original)
  assert.equal(h.linkedAt(a,'redo',library.items),change)
  commit(prepareRename(library,a,change,'redo'),'redo')
  assert.deepEqual(library,plan.draft)
  assert.equal(a.steps[0],first)
  assert.equal(b.steps[0],last)
})

test('interleaved edits, added references and removed macros cannot be partially rolled back',()=>{
  const {a,b,other,library,h,change,commit}=setup()
  commit(prepareRename(library,a,change))
  b.steps[0].note='新增说明'
  h.record(b)
  assert.throws(()=>h.linkedAt(a,'undo',library.items),/编辑历史/)
  h.move(b,'undo',library.items)
  assert.equal(h.linkedAt(a,'undo',library.items),change)
  other.steps.push(read('共享.商品'))
  assert.throws(()=>prepareRename(library,b,change,'undo'),/引用已变化/)
  other.steps[0].value.$var='共享.订单'
  assert.throws(()=>prepareRename(library,b,change,'undo'),/同名/)
  assert.throws(()=>h.linkedAt(a,'undo',[a,other]),/移除/)
  assert.equal(a.steps[0].name,'商品')
})

test('an action output and branch shadow are preserved through rename, undo and redo',()=>{
  const a=macro('outer',set('local','金额'),{kind:'if',id:'choice',left:'局部.金额',then:[
    {...set('local','金额'),id:'inner'},read('局部.金额')
  ],else:[]})
  a.action={output:'局部.金额.整数'}
  const library={items:[a]},before=structuredClone(a)
  const {key}=variableLinks([a])[0]
  const change={scope:'local',from:'金额',to:'合计',key}
  prepareRename(library,a,change).apply()
  assert.equal(a.action.output,'局部.合计.整数')
  assert.equal(a.steps[1].then[1].value.$var,'局部.金额')
  prepareRename(library,a,change,'undo').apply()
  assert.deepEqual(a,before)
  prepareRename(library,a,change,'redo').apply()
  assert.equal(a.steps[1].left,'局部.合计')
})

test('session-only values can be renamed, but never merged into an existing binding',()=>{
  const a=macro('one',read('共享.使用中'))
  const library={items:[a]}
  const change={scope:'shared',from:'临时',to:'使用中',token:{version:12}}
  assert.throws(()=>prepareRename(library,a,change),/冲突/)
  change.to='已确认'
  const plan=prepareRename(library,a,change)
  assert.deepEqual(plan.draft,library)
  assert.deepEqual(change.owners,[a])
  assert.equal(prepareRename(library,a,change,'undo').renameShared.to,'临时')
})
