import test from 'node:test'
import assert from 'node:assert/strict'
import {variableLinks,renameVariable} from '../../packs/macro/variable-links.js'

const ref=$var=>({$var})
const macro=(id,steps)=>({kind:'macro',id,steps})
const variable=(scope,name,op='set',value=1)=>({kind:'variable',scope,name,op,value})
const local=(name,op,value)=>variable('local',name,op,value)
const tool=(...list)=>({kind:'tool',args:{list}})
const group=body=>({kind:'group',body})
const choose=(then,otherwise=[])=>({kind:'if',left:'参数.条件',then,else:otherwise})
const orders=link=>link.refs.map(r=>r.order)
const byPath=(items,path)=>variableLinks(items).filter(link=>link.path===path)

test('while uses outer predicate bindings and a fresh body scope',()=>{
  const loop={id:'w',kind:'while',left:'宏.计数',op:'lt',right:ref('共享.上限'),
    extra:[{left:'局部.状态',op:'eq',right:ref('宏.计数')}],
    body:[local('状态'),tool(ref('局部.状态')),variable('macro','计数','add')]}
  const items=[macro('m',[local('状态'),variable('macro','计数'),loop,tool(ref('局部.状态'))])]
  const [outer,inner]=byPath(items,'局部.状态')
  assert.deepEqual(orders(outer),['1','3','4'])
  assert.deepEqual(orders(inner),['3.A1','3.A2'])
  renameVariable(items,outer,'外层')
  renameVariable(items,byPath(items,'宏.计数')[0],'进度')
  renameVariable(items,byPath(items,'共享.上限')[0],'总数')
  assert.equal(loop.left,'宏.进度')
  assert.deepEqual(loop.right,ref('共享.总数'))
  assert.deepEqual(loop.extra,[{left:'局部.外层',op:'eq',right:ref('宏.进度')}])
  assert.equal(loop.body[2].name,'进度')
  assert.deepEqual(loop.body[1],tool(ref('局部.状态')))
})

test('branch reads and incremental writes inherit until a local set, including its operands',()=>{
  const chooseA={...choose([
    group([local('数','read'),local('数','add')]),
    local('数','set',ref('局部.数')),
    local('数','subtract'),tool(ref('局部.数.值'))
  ],[local('数','append'),local('数','set'),local('数','read')]),id:'条件'}
  const items=[macro('main',[group([local('数')]),chooseA,local('数','read')])]
  const [outer,then,other]=variableLinks(items)
  assert.deepEqual(orders(outer),['1.A1','2.A1.A1','2.A1.A2','2.A2','2.B1','3'])
  assert.deepEqual(orders(then),['2.A2','2.A3','2.A4'])
  assert.deepEqual(orders(other),['2.B2','2.B3'])
  assert.deepEqual([outer.branch,then.branch,other.branch],['','2.A','2.B'])
  assert.deepEqual(outer.refs[2].kinds,['read','write'])
  assert.deepEqual(outer.refs[3].kinds,['read'])
  assert.deepEqual(then.refs[0].kinds,['write'])
  const copy=structuredClone(items)
  assert.deepEqual(variableLinks(copy).map(l=>l.key),[outer.key,then.key,other.key])
  const next=renameVariable(copy,then,'分支')
  assert.equal(byPath(copy,'局部.分支')[0].key,next)
  assert.deepEqual(byPath(copy,'局部.数').map(l=>l.key),[outer.key,other.key])
  assert.deepEqual(copy[0].steps[1].then[1],local('分支','set',ref('局部.数')))
  assert.deepEqual(copy[0].steps[1].then[3],tool(ref('局部.分支.值')))
  assert.deepEqual(copy[0].steps[1].else,chooseA.else)
  renameVariable(items,outer,'外层')
  assert.deepEqual(chooseA.then[1],local('数','set',ref('局部.外层')))
  assert.deepEqual(chooseA.else,[local('外层','append'),local('数'),local('数','read')])
})

test('try phases are siblings, disabled writes stay isolated and deletes end inheritance',()=>{
  const guard={kind:'try',body:[
    {...group([local('x'),tool(ref('局部.x'))]),disabled:true},
    local('x','delete'),local('x','add'),local('x','read')
  ],catch:[local('x','compareSet'),local('other')],finally:[local('x','read')]}
  const items=[macro('m',[local('x'),guard])]
  const [outer,body]=byPath(items,'局部.x')
  assert.deepEqual(orders(outer),['1','2.A2','2.B1','2.C1'])
  assert.deepEqual(outer.refs.map(r=>r.kinds),[['write'],['delete'],['read','write'],['read']])
  assert.deepEqual(body.refs.map(r=>r.disabled),[true,true,false,false])
  renameVariable(items,body,'other')
  assert.deepEqual(guard.body[0].body,[local('other'),tool(ref('局部.other'))])
  assert.deepEqual(guard.body.slice(1),[local('x','delete'),local('other','add'),local('other','read')])
  assert.deepEqual(guard.catch,[local('x','compareSet'),local('other')])
})

test('flow arguments and probe use the parent, feedback resolves after each branch',()=>{
  const flow={kind:'flow',args:{v:ref('局部.值')},probe:tool(ref('局部.值.字段')),
    branches:{yes:[local('值')],no:[local('值','add')]},feedback:{yes:'局部.值.0',no:'局部.值.1'}}
  const items=[macro('m',[local('值'),flow])]
  const [outer,branch]=variableLinks(items)
  assert.deepEqual(orders(outer),['1','2','2.B1'])
  assert.deepEqual(orders(branch),['2','2.A1'])
  assert.equal(branch.refs[0].node,flow)
  renameVariable(items,outer,'输入')
  assert.deepEqual(flow.args,{v:ref('局部.输入')})
  assert.deepEqual(flow.probe,tool(ref('局部.输入.字段')))
  assert.deepEqual(flow.feedback,{yes:'局部.值.0',no:'局部.输入.1'})
  renameVariable(items,branch,'输出')
  assert.deepEqual(flow.feedback,{yes:'局部.输出.0',no:'局部.输入.1'})
})

test('inline args and drafts use the caller, action outputs use their own frame',()=>{
  const inside={kind:'inline',id:'block',args:{v:ref('宏.数据.0')},
    drafts:{call:[{name:'',value:ref('宏.数据')}]},action:{output:'宏.数据.结果'},
    body:[variable('macro','数据'),choose([variable('macro','数据','read')])]}
  const item=macro('m',[variable('macro','数据'),group([inside])])
  item.action={output:'宏.数据.返回'}
  const items=[item,macro('other',[structuredClone(inside)])]
  const [outer,inner,other,otherInner]=variableLinks(items)
  assert.equal(outer.owner,item)
  assert.equal(outer.frame,item)
  assert.equal(inner.owner,item)
  assert.equal(inner.frame,inside)
  assert.equal(inner.frameOrder,'2.A1')
  assert.notEqual(inner.key,otherInner.key)
  assert.notEqual(outer.key,other.key)
  assert.deepEqual(orders(outer),['1','2.A1','返回值'])
  assert.equal(outer.refs.at(-1).node,null)
  assert.deepEqual(orders(inner),['2.A1','2.A1.A1','2.A1.A2.A1'])
  renameVariable(items,outer,'外')
  assert.equal(item.action.output,'宏.外.返回')
  assert.deepEqual(inside.args.v,ref('宏.外.0'))
  assert.deepEqual(inside.drafts.call[0].value,ref('宏.外'))
  assert.equal(inside.action.output,'宏.数据.结果')
  renameVariable(items,inner,'外')
  assert.equal(inside.action.output,'宏.外.结果')
  assert.equal(items[1].steps[0].action.output,'宏.数据.结果')
})

test('shared paths span macros, deduplicate per card and leave lookalikes and literal data alone',()=>{
  const path='共享.值',literal={$var:path,flag:true}
  const cas={...variable('shared','值','compareSet',ref(path)),expected:ref(path+'.0'),note:path,saveAs:'值'}
  const check={...choose([]),left:path+'.子项',right:ref(path)}
  const args={a:[{child:ref(path+'.0.子项')},ref(path+'2'),literal,path,ref('参数.值'),ref('值.字段')]}
  const a=macro('a',[cas,check,{kind:'call',args},{kind:'task',taskId:ref(path)}])
  const ignored=[{kind:'comment',note:path},{kind:'target',locators:[tool(ref(path))]}]
  const b=macro('b',[{kind:'inline',args:{},disabled:true,body:[
    variable('shared','值','wait',ref(path)),variable('shared','值','delete',ref(path)),{kind:'return',value:ref(path)}
  ]},...structuredClone(ignored)])
  a.triggers=[{args:{v:ref(path)},node:tool(ref(path))}]
  const triggers=structuredClone(a.triggers)
  const items=[a,{kind:'folder'},b]
  const [link,similar]=variableLinks(items)
  assert.equal(link.owner,null)
  assert.equal(link.frame,null)
  assert.equal(similar.path,'共享.值2')
  assert.deepEqual(link.refs.map(r=>r.item),[a,a,a,a,b,b,b])
  assert.deepEqual(link.refs.map(r=>r.kinds),[['read','write'],['read'],['read'],['read'],['read'],['delete'],['read']])
  assert.deepEqual(link.refs.map(r=>r.disabled),[false,false,false,false,true,true,true])
  renameVariable(items,link,'$&')
  assert.deepEqual(cas,{...variable('shared','$&','compareSet',ref('共享.$&')),expected:ref('共享.$&.0'),note:path,saveAs:'值'})
  assert.equal(check.left,'共享.$&.子项')
  assert.deepEqual(check.right,ref('共享.$&'))
  assert.deepEqual(args.a,[{child:ref('共享.$&.0.子项')},ref(path+'2'),{$var:path,flag:true},path,ref('参数.值'),ref('值.字段')])
  assert.deepEqual(a.steps[3].taskId,ref('共享.$&'))
  assert.deepEqual(a.triggers,triggers)
  assert.deepEqual(b.steps.slice(1),ignored)
  assert.deepEqual(b.steps[0].body[1],variable('shared','$&','delete',ref(path)))
  assert.deepEqual(b.steps[0].body[2].value,ref('共享.$&'))
})

test('ordinary results and loop items can shadow scope labels, partial shadowing blocks edits',()=>{
  const save={...tool(),saveAs:'共享'}
  const flow={kind:'flow',args:{},itemAs:'共享',branches:{body:[tool(ref('共享.x'))]},feedback:{body:'共享.x'}}
  const m=macro('m',[variable('shared','x'),flow,choose([save],[{kind:'return'}]),tool(ref('共享.x'))])
  const [x]=variableLinks([m])
  assert.deepEqual(orders(x),['1'])
  renameVariable([m],x,'y')
  assert.equal(flow.feedback.body,'共享.x')
  assert.deepEqual(m.steps[3],tool(ref('共享.x')))
  m.steps[2].else=[]
  const [ambiguous]=byPath([m],'共享.x')
  assert.throws(()=>renameVariable([m],ambiguous,'z'),/动作结果/)
  assert.deepEqual(m.steps[3],tool(ref('共享.x')))
})

test('invalid names, missing links, collisions and nested capture fail without mutation',()=>{
  const items=[macro('a',[local('外'),choose([local('里')]),variable('shared','a'),variable('macro','a'),
    tool(ref('宏.b'))]),macro('b',[tool(ref('共享.b.结果'))])]
  const before=structuredClone(items)
  const [outer,inner,shared,own]=variableLinks(items)
  for(const name of [null,'','宏.点',' 前','后 ','中\n间','\u0080']){
    assert.throws(()=>renameVariable(items,outer,name),/变量名/)
  }
  for(const [link,to] of [[outer,'里'],[inner,'外'],[shared,'b'],[own,'b']]){
    assert.throws(()=>renameVariable(items,link,to),/冲突/)
  }
  assert.throws(()=>renameVariable(items,{...outer,key:'missing'},'x'),/已变化/)
  assert.equal(renameVariable(items,outer,'外'),outer.key)
  assert.deepEqual(items,before)
})

test('renaming an inner local cannot expose an outer value after a nested delete',()=>{
  const check={...choose([]),op:'exists',left:'局部.x'}
  const nested=choose([local('x','delete'),check])
  const branch=choose([local('x'),nested])
  const items=[macro('m',[local('x'),branch])]
  const before=structuredClone(items)
  const [,inner]=byPath(items,'局部.x')
  assert.throws(()=>renameVariable(items,inner,'y'),/作用域/)
  assert.deepEqual(items,before)
  assert.equal(check.left,'局部.x')
  nested.then.pop()
  const key=renameVariable(items,inner,'y')
  assert.equal(nested.then[0].name,'y')
  assert.equal(renameVariable(items,{key},'x',{restore:true}),inner.key)
  assert.equal(nested.then[0].name,'x')
})

test('undo can restore existing shadows only if all references retain their original sources',()=>{
  const branch=choose([local('x','set',ref('局部.x')),local('x','read')])
  const items=[macro('m',[local('x'),branch])]
  const original=structuredClone(items)
  const [outer,inner]=variableLinks(items)
  for(const link of [outer,inner]){
    const key=renameVariable(items,link,'y')
    assert.throws(()=>renameVariable(items,{key},'x'),/遮蔽/)
    assert.equal(renameVariable(items,{key},'x',{restore:true}),link.key)
    assert.deepEqual(items,original)
  }
  const key=renameVariable(items,inner,'y')
  branch.then.push(tool(ref('局部.x')))
  const before=structuredClone(items)
  assert.throws(()=>renameVariable(items,{key},'x',{restore:true}),/作用域/)
  assert.deepEqual(items,before)
  branch.then.push(local('x'))
  assert.throws(()=>renameVariable(items,{key},'x',{restore:true}),/冲突/)
})
