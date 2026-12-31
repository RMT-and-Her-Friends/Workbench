import test from 'node:test'
import assert from 'node:assert/strict'
import {variableLinks} from '../../packs/macro/variable-links.js'
import {prepareRename} from '../../packs/macro/variable-rename.js'
import {stepHistory} from '../../packs/macro/history.js'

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
    h.commitLinked(change,direction,library.items)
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

test('shared rename prunes a deleted reader and an undone writer but preserves nearer independent edits',()=>{
  const {a,b,other,library,h,change,commit}=setup()
  b.steps=[]
  h.record(b)
  b.steps.push(set('macro','订单'))
  h.record(b)
  other.steps.push(set('shared','商品'))
  h.record(other)
  h.move(other,'undo')
  const plan=prepareRename(library,a,change)
  assert.deepEqual(change.owners,[a])
  assert.ok(h.can(other,'redo'))
  commit(plan)
  assert.equal(h.can(other,'redo'),false)
  assert.ok(h.can(b,'undo'))
  h.move(b,'undo')
  assert.deepEqual(b.steps,[])
  assert.equal(h.can(b,'undo'),false)
  assert.equal(h.linkedAt(a,'undo',library.items),change)
})

test('both directions of shared history invalidate newly hidden references and linked dependents',()=>{
  const {a,b,other,library,h,change,commit}=setup()
  commit(prepareRename(library,a,change))
  const c=macro('c',set('local','订单'))
  library.items.push(c)
  h.watch(c)
  other.steps.push({kind:'inline',id:'block',args:{},action:{output:'共享.商品.id'},body:[]})
  h.record(other)
  other.steps=[]
  c.steps[0].value=2
  h.commitLinked({owners:[other,c]})
  commit(prepareRename(library,a,change,'undo'),'undo')
  assert.equal(h.can(other,'undo'),false)
  assert.equal(h.can(c,'undo'),false)
  assert.equal(h.linkedAt(b,'redo',library.items),change)
  other.steps.push({kind:'flow',id:'flow',args:{},branches:{body:[]},feedback:{body:'共享.订单.id'}})
  h.record(other)
  h.move(other,'undo')
  assert.ok(h.can(other,'redo'))
  commit(prepareRename(library,a,change,'redo'),'redo')
  assert.equal(h.can(other,'redo'),false)
  assert.equal(h.linkedAt(a,'undo',library.items),change)
})

test('shared history resolves shadowing and literal values in the original snapshot',()=>{
  const {a,b,other,library,h,change,commit}=setup()
  const output=macro('output')
  output.action={enabled:true,inputs:[],output:'共享.订单'}
  library.items.push(output)
  h.watch(output)
  output.steps.push({...set('local','输出'),saveAs:'共享'})
  h.record(output)
  b.steps.unshift({...set('local','包'),saveAs:'共享'})
  h.record(b)
  other.steps.push({...set('macro','订单'),value:'共享.订单',saveAs:'共享'},read('共享.订单'))
  h.record(other)
  other.steps=[]
  h.record(other)
  commit(prepareRename(library,a,change))
  assert.equal(h.can(b,'undo'),false)
  assert.equal(h.can(output,'undo'),false)
  assert.ok(h.can(other,'undo'))
  h.move(other,'undo')
  assert.equal(other.steps[0].value,'共享.订单')
  assert.equal(other.steps[1].value.$var,'共享.订单')
})

test('redo cannot reintroduce a removed extracted action with a renamed shared binding',()=>{
  const {a,other,library,h,change,commit}=setup()
  const created=macro('child',read('共享.订单'))
  library.items.push(created)
  other.steps.push({kind:'call',id:'invoke',macroId:'child',args:{}})
  h.record(other,{created})
  h.move(other,'undo',library.items,()=>false)
  assert.ok(!library.items.includes(created)&&h.can(other,'redo'))
  commit(prepareRename(library,a,change))
  assert.equal(h.can(other,'redo'),false)
})

test('shared rename prevents restoring an expansion bookmark with the old argument binding',()=>{
  const {a,b,other,library,h,change,commit}=setup()
  other.steps.push(set('local','x'))
  h.record(other)
  const call={id:'call',kind:'call',macroId:'other',args:{值:{$var:'共享.订单.id'}}}
  b.steps=[call]
  h.record(b)
  const first=h.expansions.expand(b.steps,call,other,()=> 'new')
  h.record(b)
  commit(prepareRename(library,a,change))
  assert.equal(first.args.值.$var,'共享.商品.id')
  assert.equal(h.expansions.undoFor(b.steps,first),undefined)
})

test('local and macro renames retire obsolete expansion bookmarks without breaking ordinary undo and redo',()=>{
  for(const [scope,label] of [['local','局部'],['macro','宏']]){
    const call={kind:'call',id:'call',macroId:'b',args:{值:{$var:label+'.旧.id'}}}
    const other={kind:'call',id:'other',macroId:'b',args:{值:42}}
    const a=macro('a',set(scope,'旧'),call,other),b=macro('b',read('参数.值'))
    const library={items:[a,b]},h=stepHistory()
    h.watch(a)
    const block=h.expansions.expand(a.steps,call,b,()=> 'new')
    h.record(a)
    const untouched=h.expansions.expand(a.steps,other,b,()=> 'second')
    h.record(a)
    const saved=h.expansions.undoFor(a.steps,block)
    const change={scope,key:variableLinks([a])[0].key,from:'旧',to:'新'}
    function rename(direction,expected){
      prepareRename(library,a,change,direction).apply()
      h.commitLinked(change,direction,library.items)
      assert.equal(block.args.值.$var,label+'.'+expected+'.id')
      assert.equal(h.expansions.undoFor(a.steps,block),undefined)
      assert.equal(saved.restore(),false)
      assert.ok(h.expansions.undoFor(a.steps,untouched))
    }
    rename(undefined,'新')
    rename('undo','旧')
    h.move(a,'undo')
    h.move(a,'undo')
    assert.equal(a.steps[1],call)
    assert.equal(call.args.值.$var,label+'.旧.id')
    h.move(a,'redo')
    h.move(a,'redo')
    rename('redo','新')
  }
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
