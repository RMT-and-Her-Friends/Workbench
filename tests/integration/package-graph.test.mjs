import test from 'node:test'
import assert from 'node:assert/strict'
import {exportPackage,importPackage} from '../../packs/macro/package-graph.js'
import {walkSteps} from '../../packs/macro/action-links.js'

const folder=(id,parent=null)=>({kind:'folder',id,name:id,parent})
const macro=(id,steps=[],parent=null)=>({kind:'macro',id,name:id,parent,steps})
const tool=(id,args={})=>({kind:'tool',id,plugin:'custom',server:'tools',rawName:'run',definition:'v1',args})
const call=(id,macroId)=>({kind:'call',id,macroId,args:{}})
const ref=$var=>({$var})
const variable=(id,name)=>({kind:'variable',id,name,scope:'shared',op:'set',value:true})
const dataOf=(items,root=null)=>JSON.parse(JSON.stringify(exportPackage({items,root})))
let serial=0
const uuid=()=>'new-'+ ++serial
const load=(data,items=[],shared=[])=>importPackage({data,items,shared,uuid})

function library(){
  const run=macro('run',[{kind:'group',id:'g',title:'折叠',collapsed:true,note:'分组说明',body:[
    {...call('direct','leaf'),mode:'async',detached:true},
    {kind:'try',id:'t',body:[],catch:[{kind:'inline',id:'i',title:'展开',args:{},maxRunSeconds:17,
      body:[{...call('via','middle'),disabled:true}]}],finally:[]},
  ]}],'inner')
  const middle=macro('middle',[call('direct','leaf')],'other')
  const leaf=macro('leaf',[tool('result')],'other')
  leaf.action={enabled:true,description:'动作',inputs:[{name:'词',type:'text',default:'示例'}],
    presets:[{name:'常用',args:{词:'文本'}}]}
  return [folder('outer'),run,folder('inner','outer'),folder('empty','inner'),macro('sibling',[],'outer'),
    folder('other'),middle,leaf,macro('unused',[],'other')]
}

test('folder selection retains its tree and adds a closed dependency graph, including disabled inline calls',()=>{
  const items=library(),before=structuredClone(items)
  const data=dataOf(items,'inner')
  assert.deepEqual([data.format,data.version,data.name,data.roots],['rmt-workbench-library',1,'inner',['inner']])
  assert.deepEqual(data.items.map(i=>[i.id,i.parent]),
    [['run','inner'],['inner',null],['empty','inner'],['middle',null],['leaf',null]])
  const original=structuredClone(data)
  const {root,items:copies}=load(data,items)
  const [wrapper,run,inner,empty,middle,leaf]=copies
  assert.equal(root,inner)
  assert.equal(wrapper.kind,'folder')
  assert.deepEqual([run.parent,empty.parent,inner.parent,middle.parent,leaf.parent],
    [inner.id,inner.id,wrapper.id,wrapper.id,wrapper.id])
  const [group]=run.steps,[direct,handler]=group.body
  assert.equal(group.collapsed,true)
  assert.equal(group.note,'分组说明')
  assert.deepEqual([direct.mode,direct.detached,direct.macroId],['async',true,leaf.id])
  assert.equal(handler.catch[0].body[0].macroId,middle.id)
  assert.equal(handler.catch[0].maxRunSeconds,17)
  assert.equal(handler.catch[0].body[0].disabled,true)
  assert.equal(middle.steps[0].macroId,leaf.id)
  assert.deepEqual(leaf.action,items[7].action)
  const ids=copies.map(i=>i.id)
  for(const m of copies)if(m.steps)walkSteps(m.steps,n=>{ids.push(n.id)})
  assert.equal(new Set(ids).size,ids.length)
  assert.ok(ids.every(id=>id.startsWith('new-')))
  leaf.action.inputs[0].default='changed'
  assert.deepEqual(data,original)
  assert.deepEqual(items,before)
  data.items[0].steps[0].body[1].catch[0].maxRunSeconds=-1
  assert.throws(()=>load(data),/最长运行时间/)
})

test('single macro and full library round trips create independent copies; naming is per folder',()=>{
  const items=library(),data=dataOf(items,'run')
  assert.deepEqual(data.items.map(i=>i.id),['run','middle','leaf'])
  const first=load(data,items),second=load(data,[...items,...first.items])
  assert.equal(first.root.kind,'macro')
  assert.equal(second.root.steps[0].body[0].macroId,second.items.find(i=>i.name==='leaf').id)
  assert.notEqual(first.root.steps[0].body[0].macroId,second.root.steps[0].body[0].macroId)
  assert.deepEqual(second.renames,[{kind:'folder',from:'run',to:'run 2'}])
  const whole=dataOf(items)
  assert.deepEqual(whole.roots,['outer','other'])
  const {root,items:[wrapper,...copies]}=load(whole,items)
  assert.equal(root,wrapper)
  assert.equal(copies.length,items.length)
  assert.equal(copies[0].parent,root.id)
  assert.equal(copies[6].parent,copies[5].id)
  const single=load(dataOf(items,'leaf'),[folder('leaf'),macro('leaf 2')])
  assert.deepEqual(single.renames,[{kind:'macro',from:'leaf',to:'leaf 3'}])
  assert.equal(single.root,single.items[0])
  assert.equal(single.root.parent,null)
  assert.equal(load(dataOf(items,'empty')).root.kind,'folder')
})

test('all trigger kinds are sanitized and disarmed in both directions with fresh detector and trigger IDs',()=>{
  const hidden={grantId:'private',policy:'private',shared:'private',slot:43,runId:'private',breakpoint:true}
  const item={...macro('m',[{...tool('t',{literal:{policy:'data'}}),...hidden}]),...hidden,maxRunSeconds:42}
  item.triggers=[
    {kind:'startup',args:{词:'示例'},maxRunSeconds:0},
    {kind:'hotkey',key:'Ctrl+Shift+F9',mode:'doublePress',thresholdMs:300,window:{process:'test.exe'}},
    {kind:'daily',time:'08:15'},
    {kind:'schedule',time:'09:30',repeat:'weekly',weekdays:[2,4],startDate:'2030-01-01'},
    {kind:'interval',seconds:100,startAt:10000,endAt:20000},
    {kind:'poll',node:{...tool('poll'),...hidden},intervalMs:1500,edge:'falling'},
    {kind:'event',node:tool('event'),intervalMs:500},
    {kind:'schedule',time:'22:00',repeat:'monthly',day:'last',endDate:'2030-11-30'},
    {kind:'schedule',time:'15:45',repeat:'once',date:'2030-03-20',maxRunSeconds:604800},
    {kind:'hotkey',key:'F12',mode:'longPress',thresholdMs:500,window:'精确标题'},
  ].map((t,i)=>({...t,...hidden,id:'trigger'+i,enabled:true}))
  const data=dataOf([item])
  assert.doesNotMatch(JSON.stringify(data),/private|slot|breakpoint/)
  assert.equal(data.items[0].steps[0].args.literal.policy,'data')
  assert.ok(data.items[0].triggers.every(t=>!t.enabled))
  assert.ok(item.triggers.every(t=>t.enabled))
  const expected=structuredClone(data.items[0].triggers)
  for(const [i,t] of expected.entries()){
    const {grantId,policy,shared,slot,runId,breakpoint,node,...settings}=item.triggers[i]
    const {node:monitor,...actual}=t
    assert.deepEqual(actual,{...settings,enabled:false})
    if(node)assert.deepEqual(monitor,tool(node.id))
  }
  for(const t of data.items[0].triggers)Object.assign(t,hidden,{enabled:true})
  const {root}=load(data,[item])
  assert.equal(root.maxRunSeconds,42)
  assert.doesNotMatch(JSON.stringify(root),/private|slot|breakpoint/)
  for(const [i,t] of root.triggers.entries()){
    assert.notEqual(t.id,expected[i].id)
    expected[i].id=t.id
    if(t.node){
      assert.notEqual(t.node.id,expected[i].node.id)
      expected[i].node.id=t.node.id
    }
  }
  assert.deepEqual(root.triggers,expected)
})

test('compare-set operands, async task bindings and loop predicates follow the imported shared variable',()=>{
  const data=dataOf([macro('m',[
    {kind:'variable',id:'cas',scope:'shared',op:'compareSet',name:'x',expected:ref('共享.x.旧值'),
      value:[{nested:ref('共享.x.新值')}],saveAs:'修改成功'},
    {kind:'while',id:'loop',maxIterations:3,left:'共享.x.条件',op:'eq',right:true,
      body:[{kind:'task',op:'wait',id:'wait',taskId:ref('共享.x.任务'),timeoutMs:1000}]},
    {kind:'variable',id:'drop',scope:'shared',op:'delete',name:'x'},
  ])])
  const {root,sharedNames}=load(data,[],['x'])
  assert.deepEqual(sharedNames,['x_导入'])
  const [cas,loop,drop]=root.steps
  assert.equal(cas.name,'x_导入')
  assert.equal(cas.expected.$var,'共享.x_导入.旧值')
  assert.equal(cas.value[0].nested.$var,'共享.x_导入.新值')
  assert.equal(loop.left,'共享.x_导入.条件')
  assert.equal(loop.body[0].taskId.$var,'共享.x_导入.任务')
  assert.equal(drop.name,'x_导入')
})

test('shared collisions account for session and library names, but preserve literals and ordinary outputs',()=>{
  const flow={...tool('flow',{array:[ref('共享.名.0')]}),kind:'flow',probe:tool('probe',{x:ref('共享.名')}),
    branches:{yes:[{kind:'inline',id:'nested',title:'展开',args:{x:ref('共享.名')},
      action:{enabled:false,inputs:[],output:'共享.名.字段'},body:[variable('set','名')]}]},
    feedback:{yes:'共享.名.结果'}}
  const main=macro('main',[variable('session','会话'),variable('reserved','名_导入'),flow,
    {kind:'if',id:'if',left:'共享.会话',op:'eq',right:ref('共享.名'),
      extra:[{left:'共享.名.1',op:'exists',right:null}],then:[call('go','child')],else:[]},
    {...tool('ordinary'),saveAs:'共享'},
    {kind:'return',id:'end',value:ref('共享.名')}])
  const child=macro('child',[tool('data',{a:'共享.名',b:{$var:'共享.名',literal:true},c:ref('共享.名')})])
  child.action={enabled:true,inputs:[],output:'共享.名.路径'}
  const data=dataOf([main,child],'main'),before=structuredClone(data)
  const {root,items,renames,sharedNames}=load(data,[macro('host',[variable('host','名')])],['会话','名_导入2'])
  assert.deepEqual(new Set(sharedNames),new Set(['会话_导入','名_导入','名_导入3']))
  assert.deepEqual(renames,[{kind:'shared',from:'会话',to:'会话_导入'},{kind:'shared',from:'名',to:'名_导入3'}])
  const [session,reserved,copy,condition,,result]=root.steps
  assert.equal(session.name,'会话_导入')
  assert.equal(reserved.name,'名_导入')
  assert.equal(copy.args.array[0].$var,'共享.名_导入3.0')
  assert.equal(copy.probe.args.x.$var,'共享.名_导入3')
  assert.notEqual(copy.probe.id,'probe')
  assert.equal(copy.feedback.yes,'共享.名_导入3.结果')
  const [inline]=copy.branches.yes
  assert.equal(inline.args.x.$var,'共享.名_导入3')
  assert.equal(inline.action.output,'共享.名_导入3.字段')
  assert.equal(inline.body[0].name,'名_导入3')
  assert.equal(condition.left,'共享.会话_导入')
  assert.equal(condition.right.$var,'共享.名_导入3')
  assert.equal(condition.extra[0].left,'共享.名_导入3.1')
  assert.equal(result.value.$var,'共享.名')
  const dep=items.find(i=>i.id===condition.then[0].macroId)
  assert.equal(dep.action.output,'共享.名_导入3.路径')
  assert.deepEqual(dep.steps[0].args,{a:'共享.名',b:{$var:'共享.名',literal:true},c:ref('共享.名_导入3')})
  assert.deepEqual(data,before)
})

test('ambiguous action output shadowing cannot silently redirect a shared read',()=>{
  const data=dataOf([macro('m',[{kind:'if',id:'c',left:'共享.条件',op:'exists',right:null,
    then:[{...tool('result'),saveAs:'共享'}],else:[]},{kind:'return',id:'end',value:ref('共享.名')}])])
  assert.throws(()=>load(data,[],['名']),/同名动作结果/)
})

test('reject broken graphs, forged internal calls, invalid trigger nodes and duplicate IDs before touching the destination',()=>{
  const items=library(),before=structuredClone(items)
  const source={...macro('m',[call('call','dep')]),triggers:[
    {kind:'hotkey',id:'hk',enabled:true,key:'F8'},
    {kind:'event',id:'ev',enabled:false,intervalMs:500,node:tool('monitor')},
  ]}
  const data=dataOf([source,macro('dep')],'m')
  function reject(change,pattern){
    const invalid=structuredClone(data)
    change(invalid,invalid.items[0])
    assert.throws(()=>load(invalid,items),pattern)
  }
  reject(d=>d.version++,/版本/)
  reject(d=>d.roots.push('m'),/重复/)
  reject(d=>d.roots=['unknown'],/入口/)
  reject(d=>d.items.push(d.items[0]),/重复/)
  reject(d=>d.items.push(macro('extra')),/未被引用/)
  reject(d=>d.items.push(folder('a','b'),folder('b','a')),/文件夹/)
  reject(d=>d.items[1].parent='unknown',/位置/)
  reject(d=>d.items[1].steps=[call('recurse','m')],/循环/)
  reject((d,m)=>m.steps[0].macroId='run',/缺少/)
  reject((d,m)=>m.steps[0].macroId='dep:internal',/格式/)
  reject((d,m)=>m.steps.push({...m.steps[0]}),/格式/)
  reject((d,m)=>m.steps.push({kind:'inline',id:'i',args:{},title:'展开',body:[],macroId:'dep'}),/格式/)
  reject((d,m)=>m.steps.push({...tool('bad'),kind:'unknown'}),/无法识别/)
  reject((d,m)=>m.steps.push({...tool('bad'),drafts:{n:'1e'}}),/未完成/)
  reject((d,m)=>m.steps.push({...tool('bad'),args:{k:ref(42)}}),/变量引用/)
  reject((d,m)=>m.maxRunSeconds=605000,/最长运行/)
  reject((d,m)=>m.triggers[0].key='Ctrl+Alt+End',/快捷键/)
  reject((d,m)=>m.triggers[1].id='hk',/重复/)
  reject((d,m)=>m.triggers[1].node=call('hidden','run'),/监测/)
  reject((d,m)=>m.triggers[1].node.args.cursor='forged',/监测/)
  reject((d,m)=>m.triggers[1].node.args.query=ref('共享.变量'),/固定参数/)
  reject((d,m)=>m.triggers[1].maxRunSeconds=-1,/最长运行/)
  reject((d,m)=>m.triggers[1].kind='auto',/触发器/)
  assert.throws(()=>importPackage({data,items,uuid:()=>'hk'}),/编号/)
  assert.throws(()=>importPackage({data,items,uuid:()=>'same'}),/编号/)
  assert.throws(()=>dataOf([macro('bad',[call('call','outside')])]),/缺少/)
  assert.deepEqual(items,before)
})

test('limit deep JSON, directory chains and call paths even when visited leaf-first',()=>{
  const data=dataOf([macro('m',[tool('t')])])
  let args=data.items[0].steps[0].args
  for(let i=0;i<500;i++)args=args.n={}
  assert.throws(()=>load(data),/嵌套过深/)
  const folders=Array.from({length:65},(_,i)=>folder('f'+i,i?'f'+(i-1):null))
  assert.throws(()=>dataOf(folders),/文件夹嵌套/)
  const calls=Array.from({length:65},(_,i)=>macro('m'+i,i?[call('c','m'+(i-1))]:[]))
  assert.throws(()=>dataOf(calls),/调用层级/)
  assert.throws(()=>dataOf(calls,'m64'),/调用层级/)
})

test('a folder tree at the depth limit can still be exported after a multi-root import',()=>{
  const folders=Array.from({length:64},(_,i)=>folder('f'+i,i?'f'+(i-1):null))
  const data=dataOf([...folders,macro('other')])
  const copies=load(data).items
  assert.equal(copies.length,data.items.length)
  assert.equal(dataOf(copies).roots.length,2)
})

test('the optional wrapper never puts a full package over the host item limit',()=>{
  const items=Array.from({length:10000},(_,i)=>folder('f'+i))
  const {root,items:copies}=load(dataOf(items))
  assert.equal(copies.length,10000)
  assert.equal(root,copies[0])
  assert.throws(()=>dataOf([...items,folder('overflow')]),/1 万/)
})
