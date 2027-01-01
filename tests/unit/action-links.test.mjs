import test from 'node:test'
import assert from 'node:assert/strict'
import {findCalls,hasExecutable,macroToolSteps,planEdit,remap} from '../../packs/macro/action-links.js'

const ref=$var=>({$var})
const input=(name,type='number')=>({name,type})
const macro=(id,steps)=>({kind:'macro',id,name:id,steps})
const call=(args,macroId='target')=>({kind:'call',macroId,args})
const path=m=>'测试 / '+m.name
function plan(item,others,action,changes=[]){
  const calls=findCalls([item,...others],item)
  return planEdit({item,action,names:new Map(changes),calls,path,triggerName:t=>t.id})
}

test('find nested references in editor order, including disabled, async and hidden macros',()=>{
  const item=macro('target',[])
  const owner=macro('parent',[
    call({},'other'),
    {kind:'if',then:[],else:[{kind:'try',body:[],catch:[call({})],finally:[]}]},
    {kind:'flow',disabled:true,branches:{first:[],second:[{...call({}),mode:'async'}]}},
    {...call({}),disabled:true}
  ])
  const calls=findCalls([item,owner,{kind:'folder'}],item)
  assert.deepEqual(calls.map(c=>[c.owner.name,c.order,c.disabled,c.node.mode]),[
    ['parent','2.B1.B1',false,undefined],['parent','3.B1',true,'async'],['parent','4',true,undefined]
  ])
})

test('groups retain call order and parameter scope even when folded or disabled',()=>{
  const note='参数.数量'
  const comment={kind:'comment',note}
  const group=body=>({kind:'group',title:note,note,collapsed:true,body})
  const invoke={...call({数量:1}),note}
  const caller=macro('caller',[{...group([comment,group([invoke])]),disabled:true}])
  const end={kind:'return',note,value:ref('参数.数量')}
  const item=macro('target',[group([comment,end])])
  item.action={inputs:[input('数量')]}
  assert.equal(hasExecutable(item.steps),true)
  assert.equal(hasExecutable([...caller.steps,group([comment,group([]),{...end,disabled:true}])]),false)
  assert.deepEqual(findCalls([caller],item),[{owner:caller,node:invoke,order:'1.A2.A1',disabled:true}])
  plan(item,[caller],{inputs:[input('件数')]},[['数量','件数']]).apply()
  assert.deepEqual(invoke.args,{件数:1})
  assert.deepEqual(end.value,ref('参数.件数'))
  assert.deepEqual(item.steps,[group([{kind:'comment',note},{kind:'return',note,value:ref('参数.件数')}])])
  assert.equal(invoke.note,note)
})

test('tool policies follow active grouped calls and probes once, ignoring comments and disabled groups',()=>{
  const group=body=>({kind:'group',collapsed:true,body})
  const tool=id=>({kind:'tool',id})
  const flow={kind:'flow',id:'loop',probe:tool('probe'),branches:{body:[group([tool('active')])]}}
  const root=macro('main',[group([{kind:'comment',note:'tool'},flow,call({}),call({})]),
    {...group([tool('hidden'),call({},'unreachable')]),disabled:true}])
  const child=macro('target',[{kind:'inline',body:[group([tool('child'),call({},'main')])]}])
  const items=[root,child,macro('unreachable',[tool('unused')])]
  assert.deepEqual(macroToolSteps(root.steps,items).map(n=>n.id),['probe','active','loop','child'])
})

test('scheduled archive discovery follows nested submacros but ignores disabled calls and literal tool arguments',()=>{
  const archive={kind:'tool',plugin:'rmt-files',server:'files',rawName:'archive_files'}
  const literal={kind:'tool',plugin:'rmt-basic',server:'basic',rawName:'calculate',args:{sample:archive}}
  const invoke=call({},'archive')
  const entry=macro('timer',[literal,{kind:'if',then:[],else:[call({},'prepare')]}])
  const inline={kind:'inline',body:[{kind:'try',body:[],catch:[],finally:[invoke]}]}
  const items=[entry,macro('prepare',[inline]),macro('archive',[archive,call({},'timer')])]
  assert.deepEqual(macroToolSteps(entry.steps,items),[literal,archive])
  for(const node of [inline,invoke,archive]){
    node.disabled=true
    assert.deepEqual(macroToolSteps(entry.steps,items),[literal])
    delete node.disabled
  }
})

test('inline arguments bind in the caller, while calls in the body still track external actions',()=>{
  const nested=call({数量:ref('参数.数量')},'child')
  const block={kind:'inline',disabled:true,args:{数量:ref('参数.数量.id')},
    drafts:{call:[{name:'数量',value:ref('参数.数量')}]},
    action:{inputs:[input('数量')],output:'参数.数量'},
    body:[{kind:'return',value:ref('参数.数量')},{kind:'inline',args:{数量:ref('参数.数量')},body:[nested]}]}
  const item=macro('target',[block]),child=macro('child',[])
  item.action={inputs:[input('数量')]}
  child.action={inputs:[input('数量')]}
  const before=structuredClone([item,child])
  assert.deepEqual(findCalls([item,child],item),[])
  assert.deepEqual(findCalls([item,child],child),[{owner:item,node:nested,order:'1.A2.A1',disabled:true}])
  const undo=plan(item,[child],{inputs:[input('件数')]},[['数量','件数']]).apply()
  assert.deepEqual(block.args,{数量:ref('参数.件数.id')})
  assert.deepEqual(block.drafts.call,[{name:'数量',value:ref('参数.件数')}])
  assert.deepEqual(block.body,before[0].steps[0].body)
  assert.deepEqual(block.action,before[0].steps[0].action)
  const edit=plan(child,[item],{inputs:[input('总数')]},[['数量','总数']])
  assert.deepEqual([...edit.affected],[item])
  const undoChild=edit.apply()
  assert.deepEqual(nested.args,{总数:ref('参数.数量')})
  undoChild()
  undo()
  assert.deepEqual([item,child],before)
})

test('rename updates only bound paths, including branch feedback, trigger and draft rows, with exact rollback',()=>{
  const item=macro('target',[
    {kind:'flow',args:{literal:'参数.数量',nested:[ref('参数.数量.子项'),ref('参数.数量级')]},
      probe:{kind:'tool',args:{v:ref('参数.数量')}},
      feedback:{body:'参数.数量.id'},branches:{body:[
        {kind:'if',left:'参数.数量',right:ref('参数.数量'),then:[
          {kind:'variable',op:'compareSet',expected:ref('参数.数量'),value:ref('参数.数量')},
          {kind:'task',taskId:ref('参数.数量')},
          {...call({数量:ref('参数.数量')},'other'),drafts:{call:[{name:'数量',value:ref('参数.数量')}]}}
        ],else:[]}
      ]}},
    {kind:'return',value:{literal:{$var:'参数.数量',tag:1},source:ref('参数.数量')}}
  ])
  item.action={inputs:[input('数量')],output:'参数.数量.value'}
  item.triggers=[{id:'a',enabled:false,args:{数量:0,extra:false}}]
  const caller=macro('parent',[
    {...call({数量:ref('参数.数量')}),drafts:{action:{数量:'invalid'}}},
    {...call({数量:1}),drafts:{call:[{name:'数量',value:ref('参数.数量')},{name:'',value:null}]}}
  ])
  const before=structuredClone([item,caller])
  const edit=plan(item,[caller],{inputs:[input('件数')],output:item.action.output},[['数量','件数']])
  assert.deepEqual([item,caller],before)
  assert.deepEqual(edit.warnings,[])
  const rollback=edit.apply()
  const [flow,end]=item.steps
  assert.deepEqual(flow.args,{literal:'参数.数量',nested:[ref('参数.件数.子项'),ref('参数.数量级')]})
  assert.equal(flow.feedback.body,'参数.件数.id')
  assert.deepEqual(flow.probe.args.v,ref('参数.件数'))
  const [branch]=flow.branches.body
  assert.equal(branch.left,'参数.件数')
  assert.deepEqual(branch.right,ref('参数.件数'))
  assert.deepEqual(branch.then[0].expected,ref('参数.件数'))
  assert.deepEqual(branch.then[1].taskId,ref('参数.件数'))
  assert.deepEqual(branch.then[2].args,{数量:ref('参数.件数')})
  assert.deepEqual(branch.then[2].drafts.call[0],{name:'数量',value:ref('参数.件数')})
  assert.deepEqual(end.value,{literal:{$var:'参数.数量',tag:1},source:ref('参数.件数')})
  assert.equal(item.action.output,'参数.件数.value')
  assert.deepEqual(item.triggers[0].args,{件数:0,extra:false})
  assert.deepEqual(caller.steps[0].args,{件数:ref('参数.数量')})
  assert.deepEqual(caller.steps[0].drafts.action,{件数:'invalid'})
  assert.deepEqual(caller.steps[1].drafts.call[0],{name:'件数',value:ref('参数.数量')})
  rollback()
  assert.deepEqual([item,caller],before)
})

test('renaming an input respects loop items, phase-local outputs, feedback and later result bindings',()=>{
  const use=()=>({kind:'tool',args:{index:ref('参数.index')}})
  const loop={kind:'flow',rawName:'for_each',args:{items:ref('参数.index')},itemAs:'参数',
    probe:use(),branches:{body:[use()]},feedback:{body:'参数.index'}}
  const handler={kind:'try',body:[{...use(),saveAs:'参数'},use()],catch:[use()],finally:[]}
  const group={kind:'group',body:[{...use(),saveAs:'参数'},use()]}
  const item=macro('target',[loop,handler,group,use()])
  item.action={inputs:[input('index')],output:'参数.index'}
  const before=structuredClone(item)
  const undo=plan(item,[],{inputs:[input('位置')],output:'参数.index'},[['index','位置']]).apply()
  assert.deepEqual(loop.args.items,ref('参数.位置'))
  assert.deepEqual(loop.probe.args.index,ref('参数.位置'))
  assert.deepEqual(loop.branches.body,[use()])
  assert.equal(loop.feedback.body,'参数.index')
  for(const step of [handler.body[0],handler.catch[0],group.body[0]])assert.deepEqual(step.args.index,ref('参数.位置'))
  for(const step of [handler.body[1],group.body[1],item.steps[3]])assert.deepEqual(step,use())
  assert.equal(item.action.output,'参数.index')
  undo()
  assert.deepEqual(item,before)
})

test('ambiguous conditional parameter shadowing rejects a rename without changing any caller',()=>{
  const result={kind:'tool',args:{},saveAs:'参数'}
  const item=macro('target',[{kind:'if',left:'参数.index',right:0,then:[result],else:[]}])
  item.action={inputs:[input('index')],output:'参数.index'}
  const caller=macro('caller',[call({index:1})])
  const before=structuredClone([item,caller])
  const rename=()=>plan(item,[caller],{inputs:[input('位置')],output:'参数.index'},[['index','位置']])
  assert.throws(rename,/同名|遮蔽/)
  assert.deepEqual([item,caller],before)
  result.disabled=true
  rename().apply()
  assert.equal(item.action.output,'参数.位置')
  assert.deepEqual(caller.steps[0].args,{位置:1})
})

test('renaming into an existing path requires confirmation for conditions, drafts, feedback and output',()=>{
  const item=macro('target',[
    {kind:'if',op:'exists',left:'参数.new',right:null,then:[],else:[]},
    {kind:'while',op:'missing',left:'参数.new.id',right:null,body:[]},
    {kind:'flow',args:{v:ref('参数.old')},feedback:{body:'参数.new'},branches:{body:[]}},
    {...call({},'other'),drafts:{call:[{name:'x',value:ref('参数.new')}]}},
    {kind:'inline',args:{v:ref('参数.new')},body:[]}
  ])
  item.action={inputs:[input('old')],output:'参数.new'}
  const caller=macro('parent',[call({old:1})]),before=structuredClone([item,caller])
  const edit=plan(item,[caller],{inputs:[input('new')],output:'参数.new'},[['old','new']])
  assert.deepEqual([item,caller],before)
  assert.equal(edit.warnings.length,1)
  assert.match(edit.warnings[0],/参数\.new/)
  assert.deepEqual(edit.locations,[1,2,3,4,5].map(i=>'当前宏 · 步骤 '+i).concat('当前宏 · 返回值'))
  const undo=edit.apply()
  assert.equal(item.steps[2].args.v.$var,'参数.new')
  assert.deepEqual(caller.steps[0].args,{new:1})
  undo()
  assert.deepEqual([item,caller],before)
})

test('renaming an input flags whole-object copies and returns without rewriting downstream fields',()=>{
  const copy={kind:'variable',op:'set',scope:'local',name:'args',value:ref('参数')}
  const item=macro('target',[copy,{kind:'return',value:ref('局部.args.old')}])
  item.action={inputs:[input('old')]}
  const caller=macro('parent',[call({old:1})]),before=structuredClone([item,caller])
  const rename=()=>plan(item,[caller],{inputs:[input('new')]},[['old','new']])
  const edit=rename()
  assert.deepEqual(edit.locations,['当前宏 · 步骤 1'])
  assert.match(edit.warnings.join(''),/参数.*字段/)
  assert.deepEqual([item,caller],before)
  const undo=edit.apply()
  assert.deepEqual(item.steps,before[0].steps)
  assert.deepEqual(caller.steps[0].args,{new:1})
  undo()
  assert.deepEqual([item,caller],before)
  item.steps=[{kind:'return',value:ref('参数')}]
  assert.deepEqual(rename().locations,['当前宏 · 步骤 1'])
  item.steps=[]
  const output=plan(item,[caller],{inputs:[input('new')],output:'参数'},[['old','new']])
  assert.deepEqual(output.locations,['当前宏 · 返回值'])
})

test('swaps flag whole inputs in feedback and output only when the input can reach them',()=>{
  const save=()=>({kind:'tool',args:{},saveAs:'参数'})
  const flow={kind:'flow',args:{},branches:{a:[save()],b:[]},feedback:{a:'参数',b:'参数'}}
  const fork={kind:'if',op:'exists',left:'参数.flag',then:[save()],else:[]}
  const item=macro('target',[flow,{kind:'inline',args:{},body:[{kind:'return',value:ref('参数')}]},fork])
  item.action={inputs:[input('a'),input('b')],output:'参数'}
  const rename=()=>plan(item,[],{inputs:[input('b'),input('a')],output:'参数'},[['a','b'],['b','a']])
  const edit=rename()
  assert.deepEqual(edit.locations,['当前宏 · 步骤 1','当前宏 · 返回值'])
  assert.equal(edit.warnings.length,1)
  flow.branches.b.push(save())
  fork.else.push(save())
  assert.deepEqual(rename().locations,[])
  assert.deepEqual(rename().warnings,[])
})

test('destination capture follows only reaching paths and does not enter an inline frame',()=>{
  const save=()=>({kind:'tool',args:{},saveAs:'参数'})
  const check=()=>({kind:'if',op:'missing',left:'参数.new',right:null,then:[],else:[]})
  const fork={...check(),left:'参数.old',then:[save()],else:[{kind:'return'}]}
  const item=macro('target',[
    {kind:'inline',args:{},body:[check()],action:{output:'参数.new'}},
    {kind:'flow',args:{},feedback:{body:'参数.new'},branches:{body:[save(),check()]}},
    {kind:'flow',itemAs:'参数',args:{},feedback:{body:'参数.new'},branches:{body:[check()]}},
    fork,check()
  ])
  item.action={inputs:[input('old')],output:'参数.new'}
  const rename=()=>plan(item,[],{inputs:[input('new')],output:'参数.new'},[['old','new']])
  assert.deepEqual(rename().locations,[])
  fork.else=[]
  assert.deepEqual(rename().locations,['当前宏 · 步骤 5','当前宏 · 返回值'])
  fork.then.push({kind:'return'})
  item.steps[4].left='参数.old'
  const edit=rename()
  assert.deepEqual(edit.locations,['当前宏 · 返回值'])
  edit.apply()
  assert.equal(item.steps[4].left,'参数.new')
})

test('a dormant fallback distinguishes a possible result from an input without leaking into a reaching branch',()=>{
  const save={kind:'tool',args:{},saveAs:'参数'}
  const fork={kind:'if',op:'exists',left:'参数.flag',then:[save,{kind:'return'}],else:[{kind:'return'}]}
  const item=macro('target',[fork])
  item.action={inputs:[input('old')],output:'参数.old'}
  const rename=()=>plan(item,[],{inputs:[input('new')],output:'参数.old'},[['old','new']])
  assert.throws(rename,/遮蔽/)
  assert.equal(item.action.output,'参数.old')
  save.disabled=true
  const undo=rename().apply()
  assert.equal(item.action.output,'参数.new')
  undo()
  delete save.disabled
  item.steps=[{kind:'if',op:'exists',left:'参数.flag',then:[fork],else:[]}]
  rename().apply()
  assert.equal(item.action.output,'参数.new')
})

test('swap parameters in 50 callers without losing values or changing independent copies',()=>{
  const item=macro('target',[{kind:'return',value:[ref('参数.甲'),ref('参数.乙')]}])
  item.action={inputs:[input('甲'),input('乙')]}
  const owners=Array.from({length:50},(_,i)=>macro('m'+i,[call({甲:i,乙:i+1}),call({甲:99},'copy')]))
  const changes=[['甲','乙'],['乙','甲']]
  const edit=plan(item,owners,{inputs:[input('乙'),input('甲')]},changes)
  assert.equal(edit.affected.size,50)
  assert.deepEqual(edit.warnings,[])
  assert.deepEqual(edit.locations,[])
  edit.apply()
  owners.forEach(({steps},i)=>{
    assert.deepEqual(steps[0].args,{乙:i,甲:i+1})
    assert.deepEqual(steps[1].args,{甲:99})
  })
  assert.deepEqual(item.steps[0].value,[ref('参数.乙'),ref('参数.甲')])
  assert.deepEqual(remap({甲:0,乙:false},new Map(changes),'预设'),{乙:0,甲:false})
})

test('reject name collisions in later calls without partially updating earlier ones',()=>{
  const item=macro('target',[])
  item.action={inputs:[input('旧')]}
  const owner=macro('parent',[call({旧:1}),call({旧:2,新:3})])
  const before=structuredClone([item,owner])
  assert.throws(()=>plan(item,[owner],{inputs:[input('新')]},[['旧','新']]),/测试 \/ parent · 步骤 2.*新/)
  assert.deepEqual([item,owner],before)
  assert.throws(()=>remap({旧:0,新:false},new Map([['旧','新']]),'预设'),/预设.*重名/)
  assert.throws(()=>remap({新:0},new Map([['旧','新']]),'预设'),/预设.*重名/)
})

test('impact reports removed, changed, newly mandatory inputs and keeps old values when confirmed',()=>{
  const item=macro('target',[{kind:'return',value:ref('参数.甲')}])
  item.action={inputs:[input('甲'),input('乙'),{...input('丙','choice'),options:['一','二']}]}
  item.triggers=[{id:'定时',args:{甲:7}}]
  const owner=macro('订单',[call({甲:42})])
  const next={inputs:[input('乙','text'),{...input('丙','choice'),options:['一']},{...input('丁'),required:true}]}
  const edit=plan(item,[owner],next)
  assert.equal(edit.warnings.length,4)
  assert.deepEqual(edit.locations,['当前宏 · 步骤 1','测试 / 订单 · 步骤 1','触发器 · 定时'])
  assert.equal(item.action.inputs[0].name,'甲')
  edit.apply()
  assert.equal(item.action,next)
  assert.deepEqual(owner.steps[0].args,{甲:42})
  assert.deepEqual(item.triggers[0].args,{甲:7})
})
