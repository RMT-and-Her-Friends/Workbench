import test from 'node:test'
import assert from 'node:assert/strict'
import {extractAction,exportAction,importAction} from '../../packs/macro/action-compose.js'
import {stepTools} from '../../packs/macro/tool-dependencies.js'
import {targetIssue} from '../../packs/macro/target.js'

let serial=0
const uuid=()=>'new-'+(++serial)
const ref=$var=>({$var})
const macro=(id,steps)=>({kind:'macro',id,name:id,parent:'folder',steps})
const tool=(id,args={},saveAs='')=>({kind:'tool',id,plugin:'rmt-basic',server:'basic',rawName:'calculate',args,saveAs})
const call=(id,macroId)=>({id,kind:'call',macroId,args:{}})
const inline=(id,body)=>({kind:'inline',id,title:'展开动作',body,args:{},mode:'sync',saveAs:''})
const group=body=>({kind:'group',id:uuid(),title:'普通分组',body,collapsed:true,note:'组说明'})
const comment=()=>({kind:'comment',id:uuid(),note:'参数.文本\n第二行'})
const branch=(then,otherwise=[])=>({id:'if',kind:'if',left:'共享.允许',op:'eq',right:true,then,else:otherwise})
const flow=body=>({...tool('loop'),kind:'flow',rawName:'repeat_count',branches:{body},itemAs:'本轮'})
const variable=(scope,name,op='set')=>({kind:'variable',id:uuid(),scope,name,op,value:1})
const extract=(item,list=item.steps,start=0,count=list.length)=>extractAction({
  item,list,start,count,name:'  新动作  ',uuid,isLoop:n=>n.rawName==='repeat_count',
})

test('extract binds outer values once, preserves nested types and returns a single required result',()=>{
  const item=macro('source',[
    tool('origin',{},'记录'),
    tool('read',{data:[ref('记录.0'),ref('记录.1'),ref('参数.名称'),ref('宏.名称.id'),ref('局部.名称')],
      shared:ref('共享.当前'),literal:{$var:'普通文本',tag:1}},'内部'),
    {...call('sub','child'),args:{a:ref('内部.id'),b:ref('记录')},saveAs:'结果'},
    {kind:'return',id:'done',value:ref('结果.code')},
  ])
  const before=structuredClone(item)
  const {action,call:invoke}=extract(item,item.steps,1,2)
  assert.equal(action.parent,'folder')
  assert.equal(action.name,'新动作')
  assert.equal(action.action.output,'结果')
  assert.equal(invoke.saveAs,'结果')
  assert.equal(invoke.mode,'sync')
  assert.equal(invoke.macroId,action.id)
  assert.deepEqual(Object.values(invoke.args),['记录','参数.名称','宏.名称','局部.名称'].map(ref))
  const names=action.action.inputs.map(input=>input.name)
  assert.deepEqual(Object.keys(invoke.args),names)
  assert.ok(action.action.inputs.every(input=>input.required&&input.type==='json'))
  assert.deepEqual(action.steps[0].args.data,[ref('参数.记录.0'),ref('参数.记录.1'),ref('参数.'+names[1]),
    ref('参数.'+names[2]+'.id'),ref('参数.'+names[3])])
  assert.deepEqual(action.steps[0].args.shared,ref('共享.当前'))
  assert.deepEqual(action.steps[1].args,{a:ref('内部.id'),b:ref('参数.记录')})
  action.steps[0].args.literal.tag=5
  assert.deepEqual(item,before)
})

test('extraction never turns missing or short-circuited values into mandatory arguments',()=>{
  for(const condition of [
    {op:'missing',left:'局部.未初始化',right:null},
    {op:'exists',left:'参数.可选.字段',right:null},
    {join:'any',extra:[{op:'eq',left:'宏.可选',right:1}]},
    {join:'all',extra:[{op:'eq',left:'共享.值',right:[ref('宏.可选')]}]},
  ]){
    const item=macro('source',[{...branch([]),...condition}])
    const before=structuredClone(item)
    assert.throws(()=>extract(item),/提前读取/)
    assert.deepEqual(item,before)
  }
  const condition={...branch([]),op:'exists',right:null,
    extra:[{op:'eq',left:'结果.字段',right:ref('共享.可选')}]}
  const {action,call}=extract(macro('source',[tool('init',{},'结果'),condition]))
  assert.deepEqual(call.args,{})
  assert.deepEqual(action.steps[1],condition)
  const required={...branch([]),left:'参数.记录.启用',extra:[{op:'exists',left:'参数.记录.备注',right:null}]}
  const reused=extract(macro('source',[required]))
  assert.deepEqual(reused.call.args,{记录:ref('参数.记录')})
  assert.equal(reused.action.steps[0].extra[0].left,'参数.记录.备注')
  const guarded=macro('source',[branch([tool('skip',{value:ref('宏.可选')})]),
    {...branch([]),op:'exists',left:'宏.可选',right:null}])
  assert.throws(()=>extract(guarded),/提前读取/)
})

test('while extraction preserves loop-carried writes and shares only portable fields',()=>{
  const loop={kind:'while',id:'w',left:'宏.数',op:'lt',right:ref('参数.次数'),maxIterations:7,
    join:'all',extra:[{left:'共享.停',op:'missing',right:null}],
    body:[variable('macro','数','add'),{id:'jump',kind:'continue'}]}
  const item=macro('m',[variable('macro','数'),loop])
  assert.throws(()=>extract(item,loop.body,0,1),/上一轮|带回原宏/)
  assert.throws(()=>extract(item,item.steps,1,1),/初始化|旧值/)
  const {action,call}=extract(item)
  assert.deepEqual(call.args,{次数:ref('参数.次数')})
  assert.deepEqual(action.steps[1],loop)
  const editable=action.steps[1]
  editable.breakpoint=true
  editable.shared_inputs=['额外']
  const data=exportAction({item:action,items:[action]})
  assert.deepEqual(data.items[0].steps[1],loop)
  const copy=importAction({data,items:[],uuid}).action.steps[1]
  assert.notEqual(copy.body[0].id,loop.body[0].id)
  assert.equal(copy.maxIterations,7)
  assert.equal(copy.body[1].kind,'continue')
  for(const invalid of [0,100001,1.5,'5',null,undefined]){
    data.items[0].steps[1].maxIterations=invalid
    assert.throws(()=>importAction({data,items:[],uuid}),/格式/)
  }
  const frozen={...loop,body:[variable('macro','数','set')]}
  assert.throws(()=>extract(macro('other',[frozen])),/初始化/)
})

test('conditional reads cannot become unconditional call arguments, including probes, feedback and implicit reads',()=>{
  const unsafe=()=>tool('skip',{v:ref('宏.缺失.id')})
  for(const step of [
    branch([group([unsafe()])]),
    branch([],[variable('macro','缺失','read')]),
    branch([tool('x',{v:ref('参数.未声明')})]),
    {kind:'while',id:'w',left:'共享.循环',op:'eq',right:true,maxIterations:1,body:[unsafe()]},
    {kind:'try',id:'t',body:[unsafe()],catch:[],finally:[]},
    {kind:'try',id:'t',body:[],catch:[unsafe()],finally:[]},
    flow([unsafe()]),
    {...flow([]),feedback:{body:'宏.缺失.id'}},
    {...flow([]),probe:unsafe()},
  ]){
    const item=macro('source',[step])
    const before=structuredClone(item)
    assert.throws(()=>extract(item),/提前读取/)
    assert.deepEqual(item,before)
  }
  const guarded=branch([tool('use',{a:ref('宏.记录.id'),b:ref('参数.可选.id'),c:ref('共享.动态')})])
  const item=macro('source',[variable('macro','记录'),guarded])
  item.action={enabled:true,inputs:[{name:'可选',type:'json'}]}
  const result=extract(item,item.steps,1,1)
  assert.deepEqual(result.call.args,{记录:ref('宏.记录'),可选:ref('参数.可选')})
  assert.deepEqual(result.action.steps[0].then[0].args,
    {a:ref('参数.记录.id'),b:ref('参数.可选.id'),c:ref('共享.动态')})
  item.steps=[{...guarded,left:'宏.记录.启用'}]
  assert.deepEqual(extract(item).call.args,result.call.args)
})

test('task pause and resume retain their bound task IDs when shared as a custom action',()=>{
  const steps=['pause','resume'].map(op=>({kind:'task',id:op,op,taskId:ref('任务'),saveAs:op}))
  const {action}=extract(macro('source',steps))
  const data=exportAction({item:action,items:[action]})
  const copy=importAction({data,items:[],uuid}).action
  assert.deepEqual(copy.steps.map(({op,taskId,saveAs})=>[op,taskId,saveAs]),
    ['pause','resume'].map(op=>[op,ref('参数.任务'),op]))
  data.items[0].steps[0].op='unknown'
  assert.throws(()=>importAction({data,items:[],uuid}),/格式/)
})

test('probe, branch condition, catch, task, variable operands and flow feedback resolve in the right frame',()=>{
  const conditional={...branch([{kind:'continue',id:'next'}]),left:'本轮.index',right:ref('次数')}
  const handler={kind:'try',id:'handler',body:[{kind:'task',op:'wait',id:'task',taskId:ref('任务')}],
    catch:[tool('err',{err:ref('错误.message')})],finally:[]}
  const update={...variable('shared','全局','compareSet'),expected:ref('旧值'),value:ref('本轮')}
  const loop={...flow([conditional,handler,update]),probe:tool('probe',{a:ref('查询.id')}),feedback:{body:'反馈.id'}}
  const {action,call:invoke}=extract(macro('root',[loop]))
  assert.deepEqual(Object.keys(invoke.args),['查询','次数','任务','旧值','反馈'])
  const [n]=action.steps
  assert.deepEqual(n.probe.args.a,ref('参数.查询.id'))
  assert.equal(n.feedback.body,'参数.反馈.id')
  const [condition,caught,shared]=n.branches.body
  assert.equal(condition.left,'本轮.index')
  assert.deepEqual(condition.right,ref('参数.次数'))
  assert.deepEqual(caught.catch[0].args.err,ref('错误.message'))
  assert.deepEqual(caught.body[0].taskId,ref('参数.任务'))
  assert.deepEqual(shared.expected,ref('参数.旧值'))
  assert.deepEqual(shared.value,ref('本轮'))
  assert.equal(invoke.saveAs,'')
})

test('nested selection follows enclosing if outputs, flow feedback and declared action output',()=>{
  const body=[tool('produce',{v:ref('本轮.index')},'值')]
  const item=macro('source',[{...flow([branch(body)]),feedback:{body:'值.id'}}])
  const result=extract(item,body)
  assert.equal(result.call.saveAs,'值')
  assert.deepEqual(result.call.args,{本轮:ref('本轮')})
  const outer=macro('outer',[branch([tool('left',{},'值')],[tool('right',{},'值')])])
  outer.action={enabled:true,inputs:[],output:'值.id'}
  assert.equal(extract(outer).action.action.output,'值')
  outer.action.enabled=false
  assert.equal(extract(outer,outer.steps[0].else).call.saveAs,'值')
  assert.throws(()=>extract(item,[...body]),/重新选择/)
  assert.throws(()=>extract(item,body,-1,1),/连续步骤/)
})

test('extracting a group shares inputs, results, locals and loop control with its containing list',()=>{
  const body=[comment(),variable('local','数'),tool('make',{a:ref('输入.id'),b:ref('局部.数')},'结果')]
  const wrapper=group([group(body)])
  const item=macro('root',[tool('in',{},'输入'),wrapper,tool('out',{x:ref('结果.id')})])
  for(const {action,call} of [extract(item,item.steps,1,1),extract(item,body)]){
    assert.deepEqual(call.args,{输入:ref('输入')})
    assert.equal(call.saveAs,'结果')
    const children=action.steps[0].kind==='group'?action.steps[0].body[0].body:action.steps
    assert.deepEqual(children[0],body[0])
    assert.deepEqual(children[2].args,{a:ref('参数.输入.id'),b:ref('局部.数')})
  }
  item.steps[2].args.x=ref('局部.数')
  assert.throws(()=>extract(item,item.steps,1,1),/写入/)
  assert.throws(()=>extract(item,body),/写入/)
  item.steps=[{...flow([wrapper]),feedback:{body:'结果.id'}}]
  assert.equal(extract(item,body).call.saveAs,'结果')
  item.steps[0].feedback.body='局部.数'
  assert.throws(()=>extract(item,body),/写入/)
  delete item.steps[0].feedback
  body.push({kind:'continue',id:'next'})
  assert.throws(()=>extract(item,wrapper.body),/跨宏/)
  assert.doesNotThrow(()=>extract(item))
  assert.throws(()=>extract(macro('empty',[comment(),group([comment(),group([]),{...wrapper,disabled:true}])])),/已启用/)
})

test('group declarations flow to sibling groups and nested selections can return to an inline action',()=>{
  const first=group([variable('local','数'),tool('one',{},'甲')])
  const body=[tool('two',{a:ref('甲'),b:ref('局部.数')},'乙')]
  const block={...inline('copy',[first,group([group(body)])]),action:{enabled:true,inputs:[],output:'乙'}}
  const item=macro('root',[block])
  assert.deepEqual(extract(item,block.body).call.args,{})
  assert.equal(extract(item,body).call.saveAs,'乙')
  block.action.output='局部.数'
  assert.throws(()=>extract(item,first.body),/写入/)
})

test('extract an inline block as a single call without capturing its own variables or return',()=>{
  const block={...inline('copy',[
    variable('macro','独立'),tool('inner',{x:ref('参数.输入'),y:ref('局部.名称'),z:ref('宏.独立')},'内部'),
    {kind:'return',id:'done',value:ref('内部')},
  ]),action:{enabled:true,inputs:[{name:'输入',type:'json'}]},args:{输入:ref('局部.名称.id')},saveAs:'结果'}
  const item=macro('source',[block,tool('later',{x:ref('结果.code')})])
  const {action,call:invoke}=extract(item,item.steps,0,1)
  assert.deepEqual(invoke.args,{名称:ref('局部.名称')})
  assert.equal(invoke.saveAs,'结果')
  assert.deepEqual(action.steps[0].args,{输入:ref('参数.名称.id')})
  assert.deepEqual(action.steps[0].body,block.body)
  assert.notEqual(action.steps[0].body,block.body)
  assert.deepEqual(block.args,{输入:ref('局部.名称.id')})
  const before=macro('before',[tool('first',{},'内部'),variable('macro','独立'),block])
  assert.equal(extract(before,before.steps,0,2).call.saveAs,'')
  before.steps[0].saveAs='前置'
  block.args.输入=ref('前置.value')
  assert.equal(extract(before,before.steps,0,2).call.saveAs,'前置')
})

test('extract inside nested inline blocks uses the nearest action output and resets loop scope',()=>{
  const steps=[variable('macro','次数','add'),tool('produce',{v:ref('参数.输入.id')},'结果'),tool('hidden',{},'重名')]
  const inner={...inline('inner',[branch(steps)]),action:{enabled:true,inputs:[{name:'输入',type:'json'}],output:'结果.id'}}
  const outer={...inline('outer',[inner,tool('other',{v:ref('宏.次数')})]),action:{enabled:true,inputs:[],output:'重名'}}
  const item=macro('source',[flow([outer])])
  const {action,call:invoke}=extract(item,steps)
  assert.equal(action.parent,'folder')
  assert.deepEqual(invoke.args,{输入:ref('参数.输入')})
  assert.equal(invoke.saveAs,'结果')
  assert.equal(action.action.output,'结果')
})

for(const rawName of ['repeat_count','custom_flow'])test(rawName+' cannot capture a read before a write as a fixed input across turns',()=>{
  const init={...variable('macro','x'),value:'A'}
  const loop={...flow([
    {...variable('shared','记录','append'),value:ref('宏.x')},
    {...variable('macro','x'),value:'B'}
  ]),rawName,args:{count:2}}
  const item=macro('source',[init,loop])
  const before=structuredClone(item)
  assert.throws(()=>extract(item,loop.branches.body),/宏\.x.*上一轮/)
  assert.throws(()=>extract(item,item.steps,1,1),/宏\.x.*上一轮.*初始化/)
  assert.deepEqual(item,before)
  const {action,call}=extract(item)
  assert.deepEqual(call.args,{})
  assert.deepEqual(action.steps,before.steps)
})

test('flow arguments are evaluated once, probes can repeat, and only declared loops accept jumps',()=>{
  const loop={...flow([variable('macro','x')]),rawName:'custom_flow',args:{first:ref('宏.x')}}
  const item=macro('source',[variable('macro','x'),loop])
  assert.deepEqual(extract(item,item.steps,1,1).call.args,{x:ref('宏.x')})
  const nested=macro('nested',[variable('macro','x'),{...flow([loop]),id:'outer',rawName:'custom_flow'}])
  assert.throws(()=>extract(nested,nested.steps,1,1),/宏\.x.*上一轮/)
  assert.deepEqual(extract(nested).action.steps,nested.steps)
  loop.probe=tool('probe',{current:ref('宏.x')})
  assert.throws(()=>extract(item,item.steps,1,1),/宏\.x.*上一轮/)
  assert.deepEqual(extract(item).action.steps,item.steps)
  for(const kind of ['break','continue']){
    const controller={...flow([{kind,id:'jump'}]),rawName:'custom_flow'}
    assert.throws(()=>extract(macro('source',[controller])),/跨宏/)
    assert.doesNotThrow(()=>extract(macro('source',[flow([controller])])))
  }
})

test('a repeated selection must carry even implicit reads and conditional writes across turns',()=>{
  const body=[variable('macro','x','read'),group([branch([variable('macro','x')])])]
  const loop={kind:'while',id:'w',left:'共享.继续',op:'exists',maxIterations:2,body:[group(body)]}
  const item=macro('source',[variable('macro','x'),loop])
  assert.throws(()=>extract(item,body),/宏\.x.*上一轮/)
  body.unshift(variable('macro','x'))
  assert.deepEqual(extract(item,body).call.args,{})
})

test('preserve macro counters across loop iterations',()=>{
  const body=[variable('macro','序号','add'),tool('use',{value:ref('宏.序号')})]
  const item=macro('source',[flow(body)])
  assert.throws(()=>extract(item,body),/上一轮/)
  assert.equal(extract(item).action.steps[0].kind,'flow')
  body.unshift(variable('macro','序号'))
  assert.equal(extract(item,body).action.steps.length,3)
})

test('implicit reads seed scoped variables and locally initialized values need no arguments',()=>{
  const read={...variable('local','原值','read'),saveAs:'选值'}
  const item=macro('root',[variable('local','原值'),read,variable('macro','倍数'),
    variable('macro','倍数','add'),tool('user',{a:ref('宏.倍数'),b:ref('选值')})])
  const {action,call:invoke}=extract(item,item.steps,1,4)
  assert.deepEqual(invoke.args,{原值:ref('局部.原值')})
  assert.equal(action.steps[0].scope,'local')
  assert.equal(action.steps[0].op,'set')
  assert.deepEqual(action.steps[0].value,ref('参数.原值'))
  assert.deepEqual(action.steps.at(-1),item.steps.at(-1))
})

test('scope-named ordinary results take precedence in caller reads, action outputs and feedback',()=>{
  for(const label of ['共享','宏','局部']){
    const init={...variable('shared','x'),value:77}
    const save={...variable('local','obj'),value:{x:42},saveAs:label}
    const use=tool('read',{x:ref(label+'.x')})
    const item=macro('root',[init,save,use])
    const before=structuredClone(item)
    const {action,call}=extract(item,item.steps,1,1)
    assert.equal(call.saveAs,label)
    assert.equal(action.action.output,label)
    assert.deepEqual(action.steps,[save])
    const consumer=extract(item,item.steps,2,1)
    assert.deepEqual(consumer.call.args,{[label]:ref(label)})
    assert.deepEqual(consumer.action.steps[0].args.x,ref('参数.'+label+'.x'))
    assert.deepEqual(extract(item,item.steps,1,2).action.steps,[save,use])
    assert.deepEqual(item,before)
    const wrapped=macro('wrapped',[group([save])])
    wrapped.action={enabled:true,inputs:[],output:label+'.x'}
    assert.equal(extract(wrapped).call.saveAs,label)
    const loop={...flow([save]),feedback:{body:label+'.x'}}
    assert.equal(extract(macro('loop',[loop]),loop.branches.body).call.saveAs,label)
    const maybe=macro('maybe',[branch([save]),use])
    assert.throws(()=>extract(maybe,maybe.steps,0,1),/部分分支/)
    assert.throws(()=>extract(maybe,maybe.steps,1,1),/作用域冲突/)
  }
})

test('extracting an explicit variable read cannot bind a result hiding its scope',()=>{
  for(const [scope,label] of [['local','局部'],['macro','宏']]){
    const init={...variable(scope,'count'),value:42}
    const shadow={...variable('local','obj'),value:{count:7},saveAs:label}
    const read={...variable(scope,'count','read'),saveAs:'selected'}
    const item=macro('root',[init,shadow,read,{kind:'return',id:'done',value:ref('selected')}])
    const before=structuredClone(item)
    assert.throws(()=>extract(item,item.steps,2,1),/作用域冲突/)
    assert.deepEqual(item,before)
    shadow.saveAs='other'
    const result=extract(item,item.steps,2,1)
    assert.deepEqual(result.call.args,{count:ref(label+'.count')})
    assert.equal(result.call.saveAs,'selected')
  }
})

test('reject crossing control flow, ambiguous outputs and escaping writes without mutating the item',()=>{
  for(const kind of ['return','break','continue']){
    const item=macro('source',[branch([{kind,id:'jump'}])])
    assert.throws(()=>extract(item),/跨宏/)
  }
  for(const scope of ['local','macro']){
    const item=macro('source',[variable(scope,'计数'),branch([variable(scope,'计数','add')])])
    const before=structuredClone(item)
    assert.throws(()=>extract(item,item.steps,0,1),/写入/)
    assert.throws(()=>extract(item,item.steps[1].then),/旧值/)
    assert.deepEqual(item,before)
  }
  const outputs=macro('two',[tool('x',{},'甲'),tool('y',{},'乙'),tool('z',{x:ref('甲'),y:ref('乙')})])
  assert.throws(()=>extract(outputs,outputs.steps,0,2),/多个返回值/)
  const maybe=macro('maybe',[branch([tool('x',{},'值')]),tool('y',{x:ref('值')})])
  assert.throws(()=>extract(maybe),/部分分支/)
  assert.throws(()=>extract(macro('disabled',[{...tool('a'),disabled:true}])),/已启用/)
})

function sample(){
  const child=macro('child',[tool('leaf',{literal:{permissions:'工具参数'}},'结果')])
  const other=macro('other',[{...call('nested','child'),disabled:true}])
  const item=macro('root',[branch([{...call('first','child'),mode:'async',detached:true}]),
    {kind:'try',id:'handler',body:[],catch:[flow([call('second','other')])],finally:[]}])
  item.action={enabled:true,description:'分享示例',inputs:[{name:'词',type:'text',default:'样例'}],
    presets:[{name:'例',args:{词:'指定值'}}]}
  return {item,items:[item,other,child,macro('unrelated',[])]}
}

test('action packages preserve and validate run limits on the root and its dependencies',()=>{
  const {item,items}=sample()
  item.maxRunSeconds=120
  items[1].maxRunSeconds=0
  items[2].maxRunSeconds=604800
  const data=exportAction({item,items})
  const copies=importAction({data,items,uuid}).items
  for(const list of [data.items,copies])assert.deepEqual(list.map(m=>m.maxRunSeconds),[120,604800,0])
  for(const invalid of [-1,604801,1.5,'60',null]){
    data.items[1].maxRunSeconds=invalid
    assert.throws(()=>importAction({data,items,uuid}),/最长运行时间/)
    item.maxRunSeconds=invalid
    assert.throws(()=>exportAction({item,items}),/最长运行时间/)
  }
})

test('action imports isolate session and library shared variables across nested dependencies and commit every final name',()=>{
  const {item,items}=sample()
  const existing=[macro('existing',[variable('shared','总数')])]
  item.action.output='共享.总数.id'
  item.steps=[call('first','child'),variable('shared','会话','delete'),variable('shared','会话_导入')]
  items[2].steps=[variable('shared','总数'),inline('inner',[tool('read',{
    a:ref('共享.会话.x'),b:ref('共享.总数.id'),literal:'共享.总数.id',
  })])]
  const data=exportAction({item,items}),before=structuredClone([data,existing])
  const plan=importAction({data,items:existing,shared:['会话'],uuid})
  assert.equal(plan.root,plan.action)
  assert.deepEqual(plan.sharedNames.sort(),['会话_导入2','会话_导入','总数_导入'].sort())
  assert.equal(plan.renames.length,2)
  assert.equal(plan.root.action.output,'共享.总数_导入.id')
  assert.equal(plan.root.steps[1].name,'会话_导入2')
  assert.equal(plan.items[1].steps[0].name,'总数_导入')
  assert.deepEqual(plan.items[1].steps[1].body[0].args,
    {a:ref('共享.会话_导入2.x'),b:ref('共享.总数_导入.id'),literal:'共享.总数.id'})
  assert.deepEqual([data,existing],before)
})
test('portable targets preserve visual search options but cannot select their source or result count',()=>{
  const {item,items}=sample()
  const region={x:0,y:16,width:800,height:400}
  const locators=[
    {type:'image',args:{template_path:'C:/demo.png',similarity:0.92,grayscale:true,tolerance:8,region}},
    {type:'text',args:{text:'^确认$',language:'zh-CN',case_sensitive:true,regex:true,region}},
    {type:'color',args:{color:'#129fff',tolerance:12,region}},
    {type:'plugin',plugin:'test',server:'test/locate',rawName:'seek',definition:'v1',args:{pattern:'自定义'}},
  ]
  item.steps=[{id:'locate',kind:'target',scope:'window',windowTitle:'窗口',locators,timeoutMs:1600}]
  const data=exportAction({item,items})
  const {action}=importAction({data,items,uuid})
  assert.deepEqual(action.steps[0].locators,locators)
  assert.match(targetIssue(action.steps[0]),/插件不可用/)
  const visual={...action.steps[0],locators:locators.slice(0,3)}
  assert.equal(targetIssue(visual),'')
  for(const [i,change] of [
    [0,{max_results:1}],[0,{path:'C:/wrong.png'}],[0,{similarity:0}],[0,{grayscale:1}],
    [1,{desktop:true}],[1,{language:' '}],[1,{regex:ref('开关')}],[1,{region:{...region,width:0}}],
    [2,{window_id:'other'}],[2,{tolerance:256}],[2,{points:[]}],[2,{region:{...region,x:-1}}],
    [2,{region:{...region,extra:true}}],[2,{region:{height:1}}],
  ]){
    const bad=structuredClone(data)
    const target=bad.items[0].steps[0]
    Object.assign(target.locators[i].args,change)
    assert.ok(targetIssue({...target,locators:target.locators.slice(0,3)}))
    assert.throws(()=>importAction({data:bad,items,uuid}),/格式/)
  }
  const old={...visual,scope:'desktop',locators:[{type:'color',args:{color:'#AAbbCC'}}]}
  assert.equal(targetIssue(old),'')
  old.locators[0].drafts={tolerance:'1e'}
  assert.match(targetIssue(old),/未完成/)
})

test('action packages preserve annotations and nested calls, validate groups and regenerate IDs',()=>{
  const {item,items}=sample()
  const nested=group([{...call('sub','child'),note:'调用说明'}])
  item.steps=[{...group([comment(),nested]),disabled:true}]
  items[2].steps[0].note='工具说明'
  const data=exportAction({item,items})
  assert.deepEqual(data.items[0].steps,item.steps)
  assert.equal(data.items.length,2)
  const {action,items:[,child]}=importAction({data,items,uuid})
  const [copy]=action.steps,[annotation,inner]=copy.body,[invoke]=inner.body
  assert.deepEqual([copy.title,copy.disabled,copy.collapsed,copy.note],['普通分组',true,true,'组说明'])
  assert.equal(annotation.note,item.steps[0].body[0].note)
  assert.equal(invoke.note,'调用说明')
  assert.equal(invoke.macroId,child.id)
  assert.equal(child.steps[0].note,'工具说明')
  const ids=[copy,annotation,inner,invoke].map(n=>n.id)
  assert.equal(new Set(ids).size,4)
  for(const id of ids)assert.ok(!JSON.stringify(data).includes('"'+id+'"'))
  for(const alter of [
    n=>n.title=' ',n=>n.collapsed=1,n=>n.body={},n=>delete n.body[0].note,
    n=>n.body[1].body[0].note={},n=>n.body[1].id=n.id,
  ]){
    const bad=structuredClone(data)
    alter(bad.items[0].steps[0])
    assert.throws(()=>importAction({data:bad,items,uuid}),/格式/)
  }
})
test('round-trip includes only the dependency graph, strips runtime properties, remaps IDs and never overwrites names',()=>{
  const {item,items}=sample()
  for(const n of [...items,item.action,item.action.inputs[0],items[2].steps[0],item.steps[0].then[0]]){
    Object.assign(n,{triggers:[{enabled:true}],permissions:['授权信息'],breakpoint:true,runId:'运行记录'})
  }
  const before=structuredClone(items)
  const data=JSON.parse(JSON.stringify(exportAction({item,items})))
  assert.deepEqual(items,before)
  assert.deepEqual(data.items.map(i=>i.id),['root','child','other'])
  assert.doesNotMatch(JSON.stringify(data),/授权信息|运行记录|triggers|breakpoint|folder/)
  const source=structuredClone(data)
  const {action,items:copies}=importAction({data,items,uuid})
  assert.equal(action,copies[0])
  assert.equal(action.name,'root 2')
  assert.deepEqual(action.action.presets,item.action.presets)
  assert.ok(copies.every(n=>n.parent===null&&!items.some(i=>i.id===n.id)))
  const [,child,other]=copies
  const first=action.steps[0].then[0]
  assert.equal(first.macroId,child.id)
  assert.notEqual(first.id,'first')
  assert.equal(first.mode,'async')
  assert.equal(first.detached,true)
  assert.equal(action.steps[1].catch[0].branches.body[0].macroId,other.id)
  assert.equal(other.steps[0].macroId,child.id)
  assert.equal(other.steps[0].disabled,true)
  assert.equal(child.steps[0].args.literal.permissions,'工具参数')
  child.steps[0].args.literal.permissions='修改'
  assert.deepEqual(data,source)
  assert.deepEqual(items,before)
})

test('import rejects unknown versions, invalid steps, duplicate IDs, cycles, orphans and references outside the file',()=>{
  const lib=sample(),pack=exportAction(lib)
  function reject(alter,pattern){
    const data=structuredClone(pack)
    alter(data)
    assert.throws(()=>importAction({data,items:lib.items,uuid}),pattern)
  }
  reject(d=>d.version++,/版本/)
  reject(d=>d.items.push(macro('unused',[])),/未被引用/)
  reject(d=>d.items.push(d.items[0]),/格式/)
  reject(d=>d.items[1].steps.push(tool('leaf')),/格式/)
  reject(d=>d.items[0].steps[0].then={},/格式/)
  reject(d=>d.items[1].steps[0].kind='unexpected',/无法识别/)
  reject(d=>d.items[1].steps.push(call('bad','root')),/循环/)
  reject(d=>d.items[2].steps[0].macroId='unrelated',/缺少/)
  assert.throws(()=>importAction({data:pack,items:lib.items,uuid:()=>'root'}),/编号/)
  lib.items[2].steps.push(call('self','child'))
  assert.throws(()=>exportAction(lib),/循环/)
})

test('portable inline blocks retain their own definitions and remap only real dependencies',()=>{
  const {item,items}=sample()
  const block={...inline('copy',[inline('nested',[call('sub','child')])]),mode:'async',detached:true,maxRunSeconds:17,
    saveAs:'任务',disabled:true,breakpoint:true,args:{词:ref('参数.词')},
    action:{...item.action,output:'参数.词',permissions:['私有']}}
  item.steps=[block]
  const data=exportAction({item,items})
  assert.deepEqual(data.items.map(i=>i.id),['root','child'])
  assert.doesNotMatch(JSON.stringify(data.items[0]),/私有|breakpoint/)
  const {action,items:[,child]}=importAction({data,items,uuid})
  const [copy]=action.steps
  const [nested]=copy.body,[sub]=nested.body
  assert.deepEqual(copy.action,{...item.action,output:'参数.词'})
  assert.deepEqual(copy.args,block.args)
  assert.equal(copy.maxRunSeconds,17)
  assert.deepEqual([copy.title,copy.mode,copy.detached,copy.saveAs,copy.disabled],['展开动作','async',true,'任务',true])
  assert.ok(!Object.hasOwn(copy,'macroId')&&!Object.hasOwn(nested,'action'))
  assert.equal(sub.macroId,child.id)
  for(const node of [copy,nested,sub])assert.match(node.id,/^new-/)
  assert.equal(new Set([copy.id,nested.id,sub.id]).size,3)
  for(const [alter,pattern] of [
    [n=>n.action.inputs[0].type='unknown',/未知参数类型/],
    [n=>n.action.output='错误..路径',/返回值/],
    [n=>n.action.presets[0].args.词=42,/预设/],
    [n=>n.body[0].id=n.id,/格式/],
    [n=>n.body[0].maxRunSeconds=604801,/最长运行时间/],
    [n=>n.body={},/格式/],
    [n=>n.macroId='child',/格式/],
    [n=>n.body[0].body[0].macroId='root',/循环/],
    [n=>n.body[0].body[0].macroId='missing',/缺少/],
  ]){
    const bad=structuredClone(data)
    alter(bad.items[0].steps[0])
    assert.throws(()=>importAction({data:bad,items,uuid}),pattern)
  }
})

test('控件定位与备用点共用显式点击动作，导入导出保留选择',()=>{
  const {item,items}=sample()
  const step={id:'locate',kind:'target',scope:'foreground',locators:[
    {type:'control',args:{name:'保存'}},{type:'point',args:{x:42,y:24}}]}
  assert.match(targetIssue(step),/共用/)
  step.targetAction='click'
  item.steps=[step]
  const data=exportAction({item,items})
  const [copy]=importAction({data,items,uuid}).action.steps
  assert.equal(copy.targetAction,'click')
  assert.equal(targetIssue(copy),'')
  const tools=[]
  stepTools(copy,t=>tools.push(t.rawName))
  assert.deepEqual(tools,['find_control','click_window'])
})
