import {test} from 'node:test'
import assert from 'node:assert/strict'
import {variableSnapshot,restoreVariables,renameReferences,duplicate,flatten,groupSteps,moveSteps,selectedRoots,open,close,removeSteps,locate,preparePaste,example} from '../ui/model.ts'

test('跨宏粘贴循环只补齐引用的局部变量，保留目标已有的定义',()=>{
  const item=example(null)
  const vars=[...item.variables,{name:'未用',value:'0'}]
  const fresh=preparePaste(item.steps,vars,[])
  assert.deepEqual(fresh.added.map(v=>[v.name,v.value]),[['基础延时','250']])
  const same=preparePaste(item.steps,vars,[{name:'基础延时',type:'number',value:'800'}])
  assert.deepEqual(same.reused,['基础延时'])
  assert.deepEqual(same.added,[])
  const other=preparePaste(item.steps,vars,[{name:'基础延时',type:'text',value:'开场'}])
  assert.equal(other.added[0].name,'基础延时_2')
  assert.equal(other.nodes[0].children[1].value,'=$基础延时_2 * 2')
  assert.equal(item.steps[0].children[1].value,'=$基础延时 * 2')
})

const steps=[
  {id:'a',kind:'press',value:'A'},
  {id:'b',kind:'loop',value:'3',children:[{id:'c',kind:'wait',value:'25'}]},
  {id:'d',kind:'press',value:'D'}
]
const ids=tree=>flatten(tree).map(s=>s.id)

test('多选连同父流程时不复制两次，副本具有独立标识',()=>{
  const selected=selectedRoots(steps,new Set(['d','c','b']))
  assert.deepEqual(ids(selected),['b','c','d'])
  const copies=duplicate(selected)
  assert.equal(new Set([...ids(steps),...ids(copies)]).size,7)
  copies[0].children[0].value='1'
  assert.equal(steps[1].children[0].value,'25')
})
test('拒绝将流程移到内部，跨层移动保留顺序和原树',()=>{
  assert.equal(moveSteps(steps,new Set(['b']),{id:'c',position:'after'}),undefined)
  const next=moveSteps(steps,new Set(['d','a']),{id:'b',position:'inside'})
  assert.deepEqual(ids(next[0].children),['c','a','d'])
  assert.deepEqual(ids(steps),['a','b','c','d'])
})
test('分组不改变执行顺序或跨越流程边界',()=>{
  assert.equal(groupSteps(steps,new Set(['c','d'])),undefined)
  assert.equal(groupSteps(steps,new Set(['a','d'])),undefined)
  const {tree}=groupSteps(steps,new Set(['b','d']))
  assert.deepEqual(ids(tree[1].children),['b','c','d'])
})
test('切换标签恢复原选中指令',()=>{
  const doc={workspace:{tabs:['a'],active:'a',selected:'step'}}
  open(doc,'b')
  close(doc,'b')
  assert.equal(doc.workspace.selected,'step')
})

test('否则分支与主分支使用相同的移动、定位和复制语义',()=>{
  const tree=[...steps,{id:'f',kind:'if',value:'=1 == 0',children:[],alternates:[{kind:'else',id:'e',value:'',children:[]}]}]
  const moved=moveSteps(tree,new Set(['b']),{position:'inside',id:'f',branch:'e'})
  assert.deepEqual(ids(moved),['a','d','f','b','c'])
  assert.equal(locate(moved,'c').step.value,'25')
  assert.equal(moveSteps(moved,new Set(['f']),{position:'after',id:'c'}),undefined)
  assert.notEqual(duplicate(moved)[2].alternates[0].id,'e')
  removeSteps(moved,new Set(['b']))
  assert.deepEqual(ids(moved),['a','d','f'])
})

test('全局引用随名称更新，局部同名、相似名称和调用参数标识不变',()=>{
  const v={id:'p',name:'点',value:'0,0',type:'point'}
  const s={id:'s',kind:'call',callee:'a',bindings:{p:'$全局.点.x',q:'$全局.点数'},outputs:{out:'全局.点'}}
  const doc={items:[{id:'b',name:'调用方',steps:[s,{kind:'set',variable:'点',value:'$点'}]}]}
  assert.deepEqual(renameReferences(doc,null,v,'位置'),['调用方'])
  assert.deepEqual(s.bindings,{p:'$全局.位置.x',q:'$全局.点数'})
  assert.equal(s.outputs.out,'全局.位置')
  assert.equal(doc.items[0].steps[1].value,'$点')
  assert.deepEqual(renameReferences(doc,'a',v),['调用方'])
})
import {changes,moveItems,copyItems,recycle,restore} from '../ui/content.ts'
test('副本内部引用、移动预览与回收站恢复保持一致',()=>{
  const doc={items:[
    {id:'a',kind:'folder',name:'甲',parent:null,delay:'10'},
    {id:'b',kind:'folder',name:'乙',parent:null,delay:'20'},
    {id:'x',kind:'macro',name:'父',parent:'a',steps:[{kind:'call',id:'s',callee:'y'}]},
    {id:'y',kind:'macro',name:'子',parent:'a',delay:'1',onStop:'x',steps:[]}
  ],workspace:{tabs:['x','a'],active:'x'}}
  copyItems(doc,['a'],null)
  const [folder,x,y]=doc.items.slice(4)
  assert.equal(x.parent,folder.id)
  assert.equal(x.steps[0].callee,y.id)
  assert.equal(y.onStop,x.id)
  assert.notEqual(x.steps[0].id,'s')
  assert.equal(changes(doc,['x','y'],'b').length,1)
  moveItems(doc,['x','y'],'b')
  assert.equal(doc.items[3].delay,'1')
  recycle(doc,['b'])
  assert.equal(doc.workspace.active,'a')
  restore(doc,doc.trash[0].id)
  assert.equal(doc.items.find(i=>i.id==='x').steps[0].callee,'y')
})
import {arrange,mergeInterval} from '../ui/recording.ts'
test('录制偏好仅随完整库保存，非法间隔回落到 50 ms',()=>{
  assert.equal(mergeInterval(250),250)
  assert.equal(mergeInterval(-1),50)
  assert.equal(mergeInterval(undefined),50)
  assert.equal(scheme({version:1,items:[],workspace:{tabs:[],active:null},recording:{track:true,spacing:250}},[]).document.recording,undefined)
})
test('拖动越界取消鼠标动作，保留操作键与水平滚轮，重新整理保持步骤标识',()=>{
  const events=[
    {at:0,type:'down',key:'Ctrl+F4'},
    {at:10,type:'down',key:'left',point:'20,20'},
    {at:20,type:'pointerCancel'},
    {at:30,type:'up',key:'left',point:'21,21'},
    {at:40,type:'up',key:'Ctrl+F4'},
    {at:60,type:'move',point:'30,30'},
    {at:220,type:'wheel',point:'40,20',delta:-2,horizontal:true}]
  const first=arrange(events,50,false)
  assert.equal(first.discarded,1)
  assert.deepEqual(first.steps.map(s=>s.kind),['chord','wait','scroll'])
  assert.equal(first.steps[0].duration,'40')
  assert.equal(first.steps[2].horizontal,true)
  assert.equal(first.steps[2].delta,'-2')
  const second=arrange(events,100,true)
  assert.deepEqual(second.steps.map(s=>s.kind),['chord','move','wait','scroll'])
  assert.deepEqual(second.steps.filter(s=>s.kind!=='move').map(s=>s.id),first.steps.map(s=>s.id))
})
test('录制整理合并动作，跳过暂停时未松开的按键，保留间隔',()=>{
  const raw=[{type:'down',key:'F',at:0},{type:'up',key:'F',at:120},
    {type:'down',key:'A',at:170},{type:'pause',at:210},{type:'up',key:'A',at:220},
    {type:'down',key:'left',point:'2,3',at:270},{type:'up',key:'left',point:'8,9',at:310}]
  const {steps,discarded}=arrange(raw,50,false)
  assert.equal(discarded,1)
  assert.deepEqual(steps.map(s=>s.kind),['press','wait','drag'])
  assert.equal(steps[0].duration,'120')
  assert.equal(steps[1].value,'150')
  assert.equal(steps[2].end,'8,9')
  assert.equal(arrange(raw,200,true).steps.length,2)
})

import {scheme,mergeScheme} from '../ui/scheme.ts'
test('方案带依赖和继承值，默认副本禁用触发且全局名不碰撞',()=>{
  const lib={version:1,globals:[{id:'g',name:'次数',value:'0'}],
    workspace:{tabs:['a'],active:'a'},items:[
    {kind:'folder',id:'f',name:'文件夹',parent:null,delay:'15',target:{title:'本地'}},
    {kind:'macro',id:'a',name:'A',parent:'f',hotkey:'F2',steps:[
      {id:'s',kind:'call',value:'',callee:'b',bindings:{v:'$全局.次数'}}]},
    {kind:'macro',id:'b',parent:null,name:'B',steps:[{id:'t',kind:'wait',value:'10'}]}]}
  const out=scheme(lib,['a'])
  assert.equal(out.document.items.length,2)
  assert.equal(out.document.items[0].delay,'15')
  assert.equal(out.document.items[0].target,undefined)
  assert.equal(out.document.items[0].requiresTarget,true)
  assert.equal(out.document.workspace.active,null)
  const plan=mergeScheme(lib,out.document,false)
  const [a,b]=plan.merged.items.slice(3)
  assert.equal(a.steps[0].callee,b.id)
  assert.equal(a.steps[0].bindings.v,'$全局.次数_2')
  assert.equal(a.enabled,false)
  assert.equal(a.parent,null)
  assert.ok(plan.notes.some(n=>n.includes('按键占用')))
  assert.notEqual(mergeScheme(lib,out.document,true).merged.items[3].enabled,false)
})
test('跨库导入不继承本机绑定与收尾，清除外部文件路径',()=>{
  const lib={version:1,defaults:{target:{title:'目标'},onEnd:'other'},items:[],workspace:{tabs:[],active:null}}
  const source={...lib,defaults:{},items:[{id:'test',parent:null,kind:'macro',name:'测试',steps:[{id:'a',kind:'launchApp',value:'local.exe'}]}]}
  const {document}=scheme(source,[])
  assert.equal(document.items[0].steps[0].value,'')
  const copy=mergeScheme(lib,source,true).merged.items[0]
  assert.equal(copy.steps[0].value,'')
  assert.equal(copy.enabled,false)
  assert.equal(copy.target,null)
  assert.equal(copy.onEnd,'')
  assert.equal(source.items[0].steps[0].value,'local.exe')
})
import {complete,inputType,setParameter} from '../ui/model.ts'
test('按类型补全引用，清除引用时恢复固定值',()=>{
  const vars=[{name:'位置',type:'point'},{name:'次数'},{name:'全局.间隔'}]
  const step={kind:'click',value:'10,15'}
  assert.deepEqual(complete('$',inputType(step,vars),vars),['$位置'])
  assert.deepEqual(complete('=max(3,$全','number',vars),['=max(3,$全局.间隔'])
  assert.deepEqual(complete('=ab','number',vars),['=abs('])
  setParameter(step,'$')
  setParameter(step,'$位置')
  setParameter(step,'')
  assert.equal(step.value,'10,15')
})
test('单宏、多选、文件夹和整库保留流程、条件、调用、规则与快捷入口',()=>{
  const workspace={tabs:[],active:null}
  const doc={version:1,workspace,items:[
    {id:'f',parent:null,kind:'folder',name:'工具',steps:[],wheel:['a'],panel:['b'],mapping:{enabled:true,from:'F2',to:'G'},delay:'200',target:{title:'本机'}},
    {id:'a',parent:'f',kind:'macro',name:'甲',variables:[{name:'次数',value:'3'}],
      steps:[...['times','while','until','forever'].map((mode,i)=>({id:'l'+i,kind:'loop',mode,value:['3','=1 > 2','=1 == 1',''][i],
        children:[{id:'break'+i,kind:'break',value:''}]})),
        {id:'if',kind:'if',value:'=$次数 >= 1',children:[{id:'s',kind:'call',callee:'b',value:'',bindings:{n:'=$次数 * 2'},outputs:{n:'次数'}}],
         alternates:[{kind:'else',id:'else',value:'',children:[{id:'end',kind:'return',value:''}]}]}],
      rules:[{id:'button',button:'F6',kind:'device',action:'hold',enabled:true}]},
    {id:'b',parent:'f',kind:'macro',name:'乙',variables:[{name:'参数',id:'n',parameter:true,output:true,value:'1'}],
      steps:[{id:'one',kind:'click',value:'1,2',target:{title:'本机'}}]}]}
  for(const selection of [['a'],['a','b'],['f'],[]]){
    const exported=scheme(doc,selection)
    assert.deepEqual(exported.missing,[])
    assert.ok(!JSON.stringify(exported.document).includes('本机'))
    const {merged,missing}=mergeScheme({version:1,workspace,items:[]},exported.document,false)
    assert.deepEqual(missing,[])
    const [a,b,f]=['甲','乙','工具'].map(name=>merged.items.find(i=>i.name===name))
    assert.deepEqual(a.steps.slice(0,4).map(s=>s.mode),['times','while','until','forever'])
    const call=a.steps[4].children[0]
    assert.equal(call.callee,b.id)
    assert.equal(call.bindings.n,'=$次数 * 2')
    assert.equal(call.outputs.n,'次数')
    assert.equal(b.steps[0].target,null)
    assert.equal(a.rules[0].action,'hold')
    assert.equal(a.enabled,false)
    if(selection.length===0||selection.includes('f')){
      assert.equal(f.wheel[0],a.id)
      assert.equal(f.panel[0],b.id)
      assert.equal(f.mapping.enabled,false)
      assert.equal(f.delay,'200')
      assert.equal(a.parent,f.id)
    }else assert.equal(a.delay,'200')
  }
})
test('录制的手柄按键保留设备与时长',()=>{
  const {steps}=arrange([{type:'down',at:10,key:'Pad.A'},{type:'up',at:135,key:'Pad.A'}],50,false)
  assert.equal(steps[0].kind,'pad')
  assert.equal(steps[0].duration,'125')
  assert.equal(steps[0].value,'Pad.A')
})

test('组合条件随全局变量改名、方案导出及导入保留',()=>{
  const guard=()=>({kind:'any',not:true,children:[{kind:'expression',value:'=$全局.开关 == 0'},{kind:'sample.lock',value:'CapsLock'}]})
  const folder={id:'f',name:'快捷',kind:'folder',parent:null,steps:[],quickGuards:{panel:guard()}}
  const macro={id:'m',name:'测试',kind:'macro',parent:'f',rules:[{id:'r',kind:'edge',enabled:true,action:'press',guard:guard()}],
    steps:[{id:'s',kind:'waitCondition',value:'=1 == 1',guard:guard()}]}
  const doc={version:1,items:[folder,macro],globals:[{name:'开关',value:'1'}],workspace:{tabs:[],active:null}}
  renameReferences(doc,null,doc.globals[0],'状态')
  doc.globals[0].name='状态'
  const source=scheme(doc,['f']).document
  assert.equal(source.globals.length,1)
  const result=mergeScheme({...doc,items:[],globals:[]},source,false).merged
  const [f,m]=result.items
  assert.equal(m.enabled,false)
  for(const node of [f.quickGuards.panel,m.rules[0].guard,m.steps[0].guard]){
    assert.equal(node.not,true)
    assert.equal(node.children[0].value,'=$全局.状态 == 0')
    assert.equal(node.children[1].kind,'sample.lock')
  }
})

test('组合策略复制、导出和导入会重建按下与松开目标',()=>{
  const doc={version:1,workspace:{tabs:[],active:null},items:['a','b','c'].map(id=>({id,name:id,kind:'macro',parent:null,steps:[]}))}
  doc.items[0].rules=[{id:'r',kind:'device',action:'press',button:'F6',enabled:true,actions:[
    {kind:'count',count:3,target:'b'},{kind:'press',release:true,target:'c'},{kind:'example.restartPause'}]}]
  const source=scheme(doc,['a'])
  assert.equal(source.document.items.length,3)
  const merged=mergeScheme({...doc,items:[]},source.document,false).merged
  copyItems(doc,['a','b','c'],null)
  for(const [a,b,c] of [merged.items,doc.items.slice(3)]){
    const steps=a.rules[0].actions
    assert.deepEqual(steps,[{kind:'count',count:3,target:b.id},{kind:'press',release:true,target:c.id},{kind:'example.restartPause'}])
    assert.notEqual(b.id,'b')
    assert.notEqual(c.id,'c')
  }
  assert.equal(merged.items[0].enabled,false)
})

test('运行设置引用覆盖默认值、文件夹和宏，单宏导出保留继承的全局变量',()=>{
  const globals=['次数','延时','未用'].map(name=>({name,value:'1'}))
  const folder={kind:'folder',id:'f',name:'目录',parent:null,delay:'$全局.延时'}
  const item={kind:'macro',id:'a',name:'A',parent:'f',interval:'=$间隔 + $全局.延时',steps:[]}
  const doc={globals,defaults:{times:'$全局.次数'},items:[folder,item]}
  assert.deepEqual(renameReferences(doc,null,globals[0]),['默认设置'])
  assert.deepEqual(renameReferences(doc,null,globals[1],'等待'),['目录','A'])
  globals[1].name='等待'
  renameReferences(doc,'a',{name:'间隔'},'周期')
  assert.equal(item.interval,'=$周期 + $全局.等待')
  assert.equal(folder.delay,'$全局.等待')
  const out=scheme(doc,['a']).document
  assert.deepEqual(out.globals.map(v=>v.name),['次数','等待'])
  assert.equal(out.items[0].times,'$全局.次数')
  renameReferences(doc,null,globals[0],'轮数')
  assert.equal(doc.defaults.times,'$全局.轮数')
})

test('变量改名撤销重做同步恢复默认值、文件夹、运行设置和条件',()=>{
  for(const owner of ['m',null]){
    const name=owner?'次数':'全局.次数'
    const guard={kind:'expression',value:'=$'+name+' > 0'}
    const doc={defaults:{delay:'$全局.次数'},globals:[{name:'次数'}],items:[
      {id:'f',kind:'folder',name:'目录',limit:'$全局.次数',rules:[{guard:structuredClone(guard)}]},
      {id:'m',kind:'macro',name:'宏',parent:'f',times:'$'+name,variables:[{name:'次数'}],pins:[name],
       rules:[{guard:structuredClone(guard)}],quickGuards:{start:guard},steps:[{kind:'wait',value:'$'+name}]}
    ]}
    const renamed=structuredClone(doc)
    const variable=owner?renamed.items[1].variables[0]:renamed.globals[0]
    renameReferences(renamed,owner,variable,'轮数')
    variable.name='轮数'
    const undo=variableSnapshot(doc,renamed,owner)
    renamed.items[1].interval='999'
    const restored=structuredClone(renamed)
    restoreVariables(restored,undo)
    assert.deepEqual(restored,{...doc,items:[doc.items[0],{...doc.items[1],interval:'999'}]})
    const redo=variableSnapshot(renamed,restored,owner)
    restoreVariables(restored,redo)
    assert.deepEqual(restored,renamed)
  }
})

test('文本只改写完整引用，保留转义、内嵌美元符和文本形态的表达式',()=>{
  for(const owner of ['m',null]){
    const v={name:'描述',type:'text',value:''}
    const prefix=owner?'$':'$全局.'
    const ref=prefix+'描述'
    const literals=['\\'+ref,'前缀'+ref,'='+ref,ref+'后缀']
    const steps=['text','notify','transform','writeClipboard','textLength'].flatMap(kind=>
      literals.map(value=>({kind,value})))
    const doc={globals:owner?[]:[v],items:[
      {id:'m',name:'调用方',kind:'macro',variables:[{name:'目标',type:'text'},...(owner?[v]:[])],steps},
      {id:'b',name:'被调用',kind:'macro',variables:[{id:'p',name:'参数',type:'text',parameter:true}],steps:[]}
    ]}
    steps.push({kind:'set',variable:'目标',value:'='+ref},{kind:'call',callee:'b',bindings:{p:'前缀'+ref}})
    const before=structuredClone(steps)
    assert.deepEqual(renameReferences(doc,owner,v,'内容'),[])
    assert.deepEqual(steps,before)
    steps.push({kind:'text',value:ref},{kind:'set',variable:'目标',value:ref},{kind:'trigger',callee:'b',bindings:{p:ref}})
    assert.deepEqual(renameReferences(doc,owner,v,'内容'),['调用方'])
    assert.deepEqual(steps.slice(0,-3),before)
    assert.deepEqual(steps.slice(-3).map(s=>s.value??s.bindings.p),Array(3).fill(prefix+'内容'))
  }
})

test('导出和跨宏粘贴按接收方类型区分文本与数字表达式',()=>{
  const n={name:'次数',type:'number',value:'1'}
  const dest={name:'目标',type:'text',value:''}
  const doc={globals:[n,dest],items:[
    {id:'m',name:'宏',kind:'macro',parent:null,steps:[{id:'s',kind:'set',variable:'全局.目标',value:'=$全局.次数'}]},
    {id:'b',name:'子宏',kind:'macro',parent:null,variables:[{...dest,id:'p',parameter:true}],steps:[]}
  ]}
  assert.deepEqual(scheme(doc,['m']).document.globals,[dest])
  const steps=[{id:'c',kind:'call',callee:'b',value:'',bindings:{p:'=$次数'}}]
  assert.deepEqual(preparePaste(steps,[n],[],doc).added,[])
  doc.items[1].variables[0].type='number'
  assert.equal(preparePaste(steps,[n],[],doc).added[0].name,'次数')
})
