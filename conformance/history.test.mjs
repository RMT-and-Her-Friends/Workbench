import test from 'node:test'
import assert from 'node:assert/strict'
import {stepHistory} from '../packs/macro/history.js'
import {findCalls,planEdit} from '../packs/macro/action-links.js'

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
  const h=stepHistory(),expand=h.expansions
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

test('redo after recovery reuses the recovered action without duplicating its ID',()=>{
  const h=stepHistory(),item=macro('one',variable('n')),created=macro('action',variable('n'))
  const items=[item,created]
  h.watch(item)
  item.steps=[call(created.id)]
  h.record(item,{created})
  h.move(item,'undo',items,idle)
  const recovered={...structuredClone(created),name:'已找回'}
  items.push(recovered)
  assert.equal(h.move(item,'redo',items,idle).recovered,recovered)
  assert.equal(items.length,2)
  assert.equal(item.steps[0].macroId,recovered.id)
  h.move(item,'undo',items,idle)
  assert.equal(items[1],recovered)
})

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

function migrate(h,items,inputs,names=[]){
  const item=items[0]
  const plan=planEdit({item,action:{...item.action,enabled:true,inputs},names:new Map(names),
    calls:findCalls(items,item),path:m=>m.name})
  plan.apply()
  h.synchronize(item)
  for(const caller of plan.affected)h.synchronize(caller)
  if(plan.staleInput)h.invalidateInputs(item,items,plan.staleInput)
}

const shadowInput=()=>({...variable('obj',{old:7}),scope:'local',name:'obj',saveAs:'参数'})
const readInput=()=>({kind:'return',id:'read',value:{$var:'参数.old'}})
const oldInput=()=>({enabled:true,inputs:[{name:'old',type:'number',default:23}]})
const renameInput=(h,items)=>migrate(h,items,[{name:'new',type:'number',default:23}],[['old','new']])

for(const [field,extra] of [
  ['args',{args:{new:1000}}],
  ['drafts.action',{drafts:{action:{new:'1000'}}}],
  ['drafts.call',{drafts:{call:[{name:'new',value:1000}]}}]
])test('renaming an input cannot restore a conflicting destination in '+field,()=>{
  const h=stepHistory(),target=macro('target',{kind:'tool',id:'read',args:{x:{$var:'参数.old'}}})
  target.action=oldInput()
  const caller=macro('caller',{...call(target.id),...extra})
  const other=macro('other',{...call(target.id),args:{unrelated:1000}})
  const items=[target,caller,other]
  items.forEach(h.watch)
  const copy=h.expansions.expand(caller.steps,caller.steps[0],target,()=> 'copy')
  if(field==='args')assert.equal(copy.args.x,23)
  h.record(caller)
  caller.steps.push(variable('later'))
  h.record(caller)
  const bookmark=h.expansions.undoFor(caller.steps,copy)
  assert.ok(bookmark.restore())
  h.record(caller)
  h.move(caller,'undo')
  other.steps=[]
  h.record(other)
  renameInput(h,items)
  assert.equal(h.expansions.undoFor(caller.steps,copy),undefined)
  assert.equal(bookmark.restore(),false)
  assert.equal(h.can(caller,'redo'),false)
  h.move(caller,'undo')
  assert.deepEqual(caller.steps,[copy])
  assert.equal(h.can(caller,'undo'),false)
  h.move(caller,'redo')
  assert.deepEqual(caller.steps,[copy,variable('later')])
  assert.equal(h.can(caller,'redo'),false)
  h.move(other,'undo')
  assert.deepEqual(other.steps[0].args,{unrelated:1000})
})

for(const direction of ['undo','redo'])test('renaming an input prunes '+direction+' of a check on the destination name',()=>{
  const h=stepHistory(),item=macro('source',variable('keep'))
  item.action=oldInput()
  const check={id:'check',kind:'if',op:'exists',left:'参数.new',right:null,then:[variable('hit')],else:[]}
  if(direction==='undo')item.steps.unshift(check)
  h.watch(item)
  if(direction==='undo')item.steps.shift()
  else item.steps.unshift(check)
  h.record(item)
  if(direction==='redo')h.move(item,'undo')
  assert.ok(h.can(item,direction))
  renameInput(h,[item])
  assert.equal(h.can(item,direction),false)
  assert.deepEqual(item.steps,[variable('keep')])
})

test('renaming inputs prunes an undo that exposes an unchanged binding, preserving newer shadowed edits',()=>{
  const h=stepHistory(),item=macro('source',readInput())
  item.action=oldInput()
  h.watch(item)
  item.steps.unshift(shadowInput())
  h.record(item)
  item.steps[0].value.old=9
  h.record(item)
  renameInput(h,[item])
  assert.ok(h.can(item,'undo'))
  h.move(item,'undo')
  assert.deepEqual(item.steps,[shadowInput(),readInput()])
  assert.equal(h.can(item,'undo'),false)
})

test('renaming inputs prunes linked redo when a nested result would stop shadowing the input',()=>{
  const h=stepHistory(),shadow=shadowInput()
  const item=macro('source',{kind:'group',id:'outer',body:[shadow,
    {kind:'group',id:'inner',body:[readInput()]}]})
  item.action=oldInput()
  const other=macro('other',variable('other')),items=[item,other],change={owners:items}
  items.forEach(h.watch)
  shadow.disabled=true
  other.steps[0].value=2
  h.commitLinked(change)
  delete shadow.disabled
  other.steps[0].value=1
  h.commitLinked(change,'undo')
  renameInput(h,items)
  for(const owner of items)assert.equal(h.can(owner,'redo'),false)
})

test('renaming an input preserves a shadowed fallback and undo when both branches return',()=>{
  const branch=id=>[{...shadowInput(),id},{kind:'return',id:id+'-end',value:1}]
  const fork={kind:'if',id:'check',op:'exists',left:'参数.flag',then:branch('yes'),else:branch('no')}
  const h=stepHistory(),item=macro('source',fork)
  item.action={...oldInput(),output:'参数.old'}
  fork.else[1].disabled=true
  h.watch(item)
  delete fork.else[1].disabled
  h.record(item)
  renameInput(h,[item])
  assert.equal(item.action.inputs[0].name,'new')
  assert.equal(item.action.output,'参数.old')
  assert.ok(h.can(item,'undo'))
  h.move(item,'undo')
  assert.equal(item.steps[0].else[1].disabled,true)
  assert.equal(item.action.output,'参数.old')
  assert.ok(h.can(item,'redo'))
  h.move(item,'redo')
  assert.equal(item.steps[0].else[1].disabled,undefined)
  assert.equal(item.action.output,'参数.old')
})

test('a migrated output keeps unrelated undo and redo but cannot switch to a shadowing result',()=>{
  const h=stepHistory(),item=macro('source',shadowInput(),variable('step'))
  item.action={...oldInput(),output:'参数.old'}
  h.watch(item)
  item.steps.shift()
  h.record(item)
  for(const value of [2,3]){
    item.steps[0].value=value
    h.record(item)
  }
  h.move(item,'undo')
  renameInput(h,[item])
  assert.equal(item.action.output,'参数.new')
  assert.ok(h.can(item,'undo'))
  assert.ok(h.can(item,'redo'))
  h.move(item,'redo')
  assert.deepEqual(item.steps,[variable('step',3)])
  h.move(item,'undo')
  h.move(item,'undo')
  assert.deepEqual(item.steps,[variable('step',1)])
  assert.equal(h.can(item,'undo'),false)
  assert.equal(item.action.output,'参数.new')
})

test('historical output paths also resolve against the shadowing results of their snapshot',()=>{
  const h=stepHistory(),item=macro('source',variable('x'))
  item.action={...oldInput(),output:'参数.old'}
  h.watch(item)
  item.steps.push(shadowInput())
  h.record(item)
  renameInput(h,[item])
  assert.equal(item.action.output,'参数.old')
  assert.equal(h.can(item,'undo'),false)
})

test('input migrations invalidate detached expansion undo even after the ordinary stack was reset',()=>{
  for(const [inputs,names] of [
    [[{name:'新',type:'number'}],[['旧','新']]],
    [[],[]],
    [[{name:'旧',type:'text'}],[]]
  ]){
    const h=stepHistory(),target=macro('target',variable('n')),caller=macro('caller',call('target'))
    const items=[target,caller]
    target.action={enabled:true,inputs:[{name:'旧',type:'number'}]}
    caller.steps[0].args={旧:2}
    items.forEach(h.watch)
    const first=h.expansions.expand(caller.steps,caller.steps[0],target,()=> 'new')
    h.synchronize(caller)
    const undo=h.expansions.undoFor(caller.steps,first)
    assert.ok(undo)
    migrate(h,items,inputs,names)
    assert.equal(h.expansions.undoFor(caller.steps,first),undefined)
    assert.equal(undo.restore(),false)
    assert.equal(caller.steps[0],first)
  }
})

test('undoing a deletion restores the flattened copy without its stale call, unrelated calls keep undo',()=>{
  const h=stepHistory(),target=macro('target',{id:'s',kind:'tool',args:{x:{$var:'参数.旧'}}})
  target.action={enabled:true,inputs:[{name:'旧',type:'number'}]}
  const other={...structuredClone(target),id:'other'}
  const caller=macro('caller',{...call(target.id),args:{旧:1}},{...call(other.id),id:'second',args:{旧:2}})
  const items=[target,other,caller]
  items.forEach(h.watch)
  const first=h.expansions.expand(caller.steps,caller.steps[0],target,()=> 'new')
  const second=h.expansions.expand(caller.steps,caller.steps[1],other,()=> 'other')
  assert.equal(first.kind,'tool')
  h.record(caller)
  caller.steps.shift()
  h.record(caller)
  migrate(h,items,[{name:'新',type:'number'}],[['旧','新']])
  h.move(caller,'undo')
  assert.equal(caller.steps[0],first)
  assert.equal(h.expansions.undoFor(caller.steps,first),undefined)
  assert.ok(h.expansions.undoFor(caller.steps,second).restore())
})

test('renames prune stale calls on either stack, including drafts and linked changes, without losing newer edits',()=>{
  const h=stepHistory(),target=macro('target'),a=macro('a'),b=macro('b'),other=macro('other')
  const items=[target,a,b,other]
  target.action={enabled:true,inputs:[{name:'旧',type:'number'}]}
  const invoke={...call(target.id),args:{旧:2},disabled:true}
  a.steps=[{id:'block',kind:'inline',args:{},body:[invoke]}]
  items.forEach(h.watch)
  a.steps=[]
  b.steps.push(variable('b'))
  h.commitLinked({owners:[a,b]})
  a.steps.push(variable('a'))
  h.record(a)
  b.steps.push({...call(target.id),drafts:{call:[{name:'旧',value:42}]}})
  h.record(b)
  h.move(b,'undo')
  other.steps=[{...call('otherTarget'),args:{旧:1}}]
  h.record(other)
  migrate(h,items,[{name:'新',type:'number'}],[['旧','新']])
  assert.equal(h.can(b,'undo'),false)
  assert.equal(h.can(b,'redo'),false)
  assert.ok(h.can(a,'undo'))
  h.move(a,'undo')
  assert.deepEqual(a.steps,[])
  assert.equal(h.can(a,'undo'),false)
  assert.ok(h.can(other,'undo'))
})

test('historical source bindings respect inline scope, and incompatible type changes invalidate stale calls',()=>{
  const h=stepHistory(),target=macro('target'),caller=macro('caller',call('target'))
  const items=[target,caller]
  target.action={enabled:true,inputs:[{name:'旧',type:'number'}]}
  const read={kind:'return',id:'value',value:{$var:'参数.旧'}}
  target.steps=[read]
  caller.steps[0].args={旧:1}
  items.forEach(h.watch)
  target.steps=[]
  h.record(target)
  target.steps=[{id:'inner',kind:'inline',args:{},body:[read]}]
  h.record(target)
  h.move(target,'undo')
  caller.steps[0].args={}
  h.record(caller)
  migrate(h,items,[{name:'旧',type:'number',default:5}])
  assert.ok(h.can(caller,'undo'))
  migrate(h,items,[{name:'旧',type:'text'}])
  assert.equal(h.can(caller,'undo'),false)
  assert.equal(h.can(target,'undo'),false)
  assert.ok(h.can(target,'redo'))
  h.move(target,'redo')
  assert.deepEqual(target.steps[0].body,[read])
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

test('deleting a shared owner prunes transitively in both directions without losing independent edits',()=>{
  const h=stepHistory()
  const items=['a','b','c','d','e','f'].map(id=>macro(id,variable(id)))
  const [a,b,c,d,e,f]=items
  items.forEach(h.watch)
  function edit(...owners){
    for(const owner of owners)owner.steps[0].value++
    const change={owners}
    h.commitLinked(change)
    return change
  }
  function undo(change){
    for(const owner of change.owners)owner.steps[0].value--
    h.commitLinked(change,'undo')
  }
  edit(a,b)
  edit(b,c)
  const independent=edit(a,f)
  const first=edit(c,d),second=edit(d,e)
  undo(second)
  undo(first)
  assert.deepEqual(new Set(h.forgetImpact(c)),new Set([a,b,c,d,e]))
  assert.equal(h.can(c,'undo'),true)
  assert.equal(h.can(c,'redo'),true)
  h.forget(c)
  for(const owner of [b,c,d,e]){
    assert.equal(h.can(owner,'undo'),false)
    assert.equal(h.can(owner,'redo'),false)
  }
  assert.equal(h.linkedAt(a,'undo',items),independent)
  undo(independent)
  assert.equal(h.can(a,'undo'),false)
  assert.equal(a.steps[0].value,2)
  assert.equal(h.linkedAt(f,'redo',items),independent)
})

test('undoing extraction keeps an unchanged action with a linked redo in another macro',()=>{
  const h=stepHistory(),a=macro('a',variable('x')),b=macro('b'),created=macro('action',variable('x'))
  const items=[a,b,created]
  items.forEach(h.watch)
  a.steps=[call(created.id)]
  h.record(a,{created})
  const change={owners:[b,created]}
  created.steps[0].value=2
  h.commitLinked(change)
  created.steps[0].value=1
  h.commitLinked(change,'undo')
  assert.equal(h.move(a,'undo',items,idle).kept,created)
  assert.equal(h.linkedAt(b,'redo',items),change)
})

function targetWith(id,extra={}){
  return {...macro('target',variable('step')),action:{enabled:true,inputs:[
    {id,name:'数量',type:'number',...extra},{id:'keep',name:'其他',type:'number'}
  ]}}
}
const argument=()=>({...call('target'),args:{数量:7}})

test('restore preview includes linked histories of a deleted call without mutating either stack',()=>{
  const h=stepHistory(),target=targetWith('before'),restored=targetWith('after')
  const a=macro('a',{id:'outer',kind:'inline',disabled:true,body:[argument()]})
  const b=macro('b'),c=macro('c'),other=macro('other',{...call('target'),args:{其他:9}})
  const items=[a,b,c,other,target]
  items.forEach(h.watch)
  b.steps.push(variable('b'))
  c.steps.push(variable('c'))
  h.commitLinked({owners:[b,c]})
  a.steps=[]
  b.steps=[]
  const deletion={owners:[a,b]}
  h.commitLinked(deletion)
  a.steps.push(variable('later'))
  h.record(a)
  other.steps=[]
  h.record(other)
  assert.deepEqual(new Set(h.restoreImpact(items,[restored])),new Set([a,b,c]))
  assert.throws(()=>h.linkedAt(b,'undo',items),/编辑历史已变化/)
  assert.ok(h.can(c,'undo'))
  h.applyRestore(items,[restored])
  assert.equal(h.can(b,'undo'),false)
  assert.equal(h.can(c,'undo'),false)
  h.move(a,'undo')
  assert.deepEqual(a.steps,[])
  assert.equal(h.can(a,'undo'),false)
  h.move(other,'undo')
  assert.deepEqual(other.steps[0].args,{其他:9})
})

test('recovering a deleted target compares draft keys by input ID, preserving compatible redo',()=>{
  for(const draft of [{action:{数量:'7'}},{call:[{name:'数量',value:7}]}]){
    const h=stepHistory(),target=targetWith('before'),caller=macro('caller')
    h.watch(caller)
    caller.steps.push({...call(target.id),drafts:draft})
    h.record(caller)
    h.move(caller,'undo')
    h.remove(target)
    const same=targetWith('before'),different=targetWith('other')
    assert.deepEqual(h.restoreImpact([caller],[same]),[])
    assert.deepEqual(h.restoreImpact([caller],[different]),[caller])
    h.applyRestore([caller],[same])
    assert.ok(h.can(caller,'redo'))
    h.remove(same)
    h.applyRestore([caller],[different])
    assert.equal(h.can(caller,'redo'),false)
  }
})

test('recovery invalidates detached expansion bookmarks only after confirmation',()=>{
  const h=stepHistory(),target=targetWith('old'),caller=macro('caller',argument())
  h.watch(caller)
  const first=h.expansions.expand(caller.steps,caller.steps[0],target,()=> 'copy')
  h.synchronize(caller)
  const undo=h.expansions.undoFor(caller.steps,first)
  h.remove(target)
  const replacements=[macro('parent'),targetWith('new')]
  assert.deepEqual(h.restoreImpact([caller],replacements),[caller])
  assert.ok(h.expansions.undoFor(caller.steps,first))
  h.applyRestore([caller],replacements)
  assert.equal(undo.restore(),false)
  assert.equal(h.expansions.undoFor(caller.steps,first),undefined)
  assert.equal(caller.steps[0],first)
})

test('restoring a default only discards calls that inherit it',()=>{
  const h=stepHistory(),target=targetWith('input',{default:2})
  const implicit=macro('implicit',call(target.id)),explicit=macro('explicit',argument())
  for(const caller of [implicit,explicit]){
    h.watch(caller)
    caller.steps=[]
    h.record(caller)
  }
  const items=[implicit,explicit,target],replacements=[targetWith('input',{default:9})]
  assert.deepEqual(h.restoreImpact(items,replacements),[implicit])
  h.applyRestore(items,replacements)
  assert.equal(h.can(implicit,'undo'),false)
  h.move(explicit,'undo')
  assert.deepEqual(explicit.steps,[argument()])
})

test('a pending extraction reuses a recovered target only if its argument still matches',()=>{
  for(const id of ['old','new']){
    const h=stepHistory(),item=macro('caller',variable('step')),created=targetWith('old')
    const items=[item,created],restored=targetWith(id)
    h.watch(item)
    item.steps=[argument()]
    h.record(item,{created})
    h.move(item,'undo',items,idle)
    assert.deepEqual(items,[item])
    assert.deepEqual(h.restoreImpact(items,[restored]),id==='old'?[]:[item])
    h.applyRestore(items,[restored])
    items.push(restored)
    if(id==='old')assert.equal(h.move(item,'redo',items,idle).recovered,restored)
    else assert.equal(h.move(item,'redo',items,idle),undefined)
    assert.deepEqual(items,[item,restored])
  }
})

test('deleting a recovered action again never resurrects its superseded extraction body',()=>{
  const h=stepHistory(),item=macro('caller',variable('step')),created=targetWith('old')
  const items=[item,created],recovered=targetWith('old')
  h.watch(item)
  item.steps=[argument()]
  h.record(item,{created})
  h.move(item,'undo',items,idle)
  h.applyRestore(items,[recovered])
  items.push(recovered)
  h.remove(items.pop())
  h.move(item,'redo',items,idle)
  assert.deepEqual(items,[item])
})

test('redo cannot recreate an extracted action containing stale nested calls',()=>{
  for(const edit of ['restore','rename']){
    const h=stepHistory(),item=macro('caller',variable('step')),target=targetWith('old')
    const created=macro('extracted',{id:'block',kind:'group',disabled:true,body:[argument()]})
    const items=[target,item,created]
    items.forEach(h.watch)
    item.steps=[call(created.id)]
    h.record(item,{created})
    h.move(item,'undo',items,idle)
    if(edit==='restore'){
      const restored=targetWith('new')
      assert.deepEqual(h.restoreImpact(items,[restored]),[item])
      h.applyRestore(items,[restored])
    }else migrate(h,items,[{id:'old',name:'改名',type:'number'},target.action.inputs[1]])
    assert.equal(h.can(item,'redo'),false)
    assert.deepEqual(items,[target,item])
  }
})

test('whole-library reload clears input identities, undo stacks and outstanding expansion handles',()=>{
  const h=stepHistory(),target=targetWith('old'),caller=macro('caller',argument()),bookmarks=h.expansions
  h.watch(caller)
  const first=bookmarks.expand(caller.steps,caller.steps[0],target,()=> 'copy')
  h.record(caller)
  const handle=bookmarks.undoFor(caller.steps,first)
  h.remove(target)
  h.clear()
  assert.equal(h.expansions,bookmarks)
  assert.equal(handle.restore(),false)
  assert.equal(h.can(caller,'undo'),false)
  const next=macro('new',argument())
  h.watch(next)
  next.steps=[]
  h.record(next)
  assert.deepEqual(h.restoreImpact([next],[target]),[next])
})
