import assert from 'node:assert/strict'
import test from 'node:test'
import {planLegacy} from '../../packs/macro/legacy-import.js'
import {hasExecutable,walkSteps} from '../../packs/macro/action-links.js'

const tools=[{plugin:'rmt-basic',server:'basic',rawName:'wait',definition:'actual',macro:{macro:true}},
  {plugin:'rmt-basic',server:'basic',rawName:'repeat_count',definition:'actual',flow:{loop:true}}]
const old=(key,source,meta={})=>({key,folders:['宏库','运行'],folderKeys:['table:A','module:A.M'],name:key,source,meta})
const config=(macros,links={})=>({macros,warnings:[],files:{'submacrofile.toml':{
  UserSettings:Object.fromEntries(Object.entries(links).map(([name,Serial])=>[name,
    JSON.stringify({Serial,InsertCount:1,CallType:'插入到当前宏'})]))
}}})
function plan(data,items=[],sharedNames=[]){
  let n=0
  return planLegacy({data,items,filename:'备份.rmt',tools,uuid:()=>String(++n),sharedNames})
}

test('legacy preview is isolated, creates unique names, and imports only the selected dependency closure',()=>{
  const items=[{id:'foreign',kind:'folder',parent:null,name:'旧版 · 备份'}]
  const data=config([old('A','宏操作1'),old('B','宏操作2'),old('C','间隔_5',{Serial:'ref'}),{
    ...old('D','间隔_3'),name:'C',folders:['宏库','其他'],folderKeys:['table:A','module:A.N']
  }],{宏操作1:'B',宏操作2:'ref'})
  const original=structuredClone(data)
  const {entries,root,selection}=plan(data,items)
  assert.equal(items.length,1)
  assert.deepEqual(data,original)
  assert.equal(root.name,'旧版 · 备份 2')
  assert.deepEqual(selection(new Set()).items,[])
  const chosen=selection(new Set([entries[0].item.id]))
  assert.deepEqual(chosen.items.map(m=>m.name),[root.name,'宏库','运行','A','B','C'])
  const [a,b,c]=chosen.macros
  assert.equal(a.steps[0].macroId,b.id)
  assert.equal(b.steps[0].macroId,c.id)
  assert.ok(chosen.macros.every(m=>hasExecutable(m.steps)))
  assert.equal(c.steps[0].definition,'actual')
})

test('legacy folders follow table, group and module identities even with identical display names',()=>{
  const row=(key,table,group,module)=>({...old(key,'间隔_1'),name:'测试',folders:['表','组','模块'],
    folderKeys:['table:'+table,'group:'+group,'module:'+module]})
  const {entries,selection}=plan(config([
    row('a','A','g1','A.m1'),row('b','A','g1','A.m1'),row('c','A','g1','A.m2'),
    row('d','A','g2','A.m3'),row('e','B','g1','B.m1')
  ]))
  assert.deepEqual(entries.map(e=>e.path),['表 / 组 / 模块 / 测试','表 / 组 / 模块 / 测试 2',
    '表 / 组 / 模块 2 / 测试','表 / 组 2 / 模块 / 测试','表 2 / 组 / 模块 / 测试'])
  assert.equal(entries[0].item.parent,entries[1].item.parent)
  assert.equal(new Set(entries.map(e=>e.item.parent)).size,4)
  assert.deepEqual(selection(new Set([entries[2].item.id])).items.map(m=>m.name),
    ['旧版 · 备份','表','组','模块 2','测试'])
})

test('legacy conflicts isolate deletes, writes and nested reads across the selected call graph',()=>{
  const data=config([old('caller','变量_count_1,宏操作1'),old('child','如果1,变量1,变量2'),
    old('other','变量_单独_3')],{宏操作1:'child'})
  data.files['variablefile.toml']={UserSettings:{
    变量1:JSON.stringify({ToggleArr:[1],VariableArr:['count'],OperaTypeArr:['删除']}),
    变量2:JSON.stringify({ToggleArr:[1],VariableArr:['count_导入2'],OperaTypeArr:['字符'],CopyVariableArr:['共享.count']})}}
  data.files['comparefile.toml']={UserSettings:{如果1:JSON.stringify({
    ToggleArr:[1,1],NameArr:['{count}','{会话}'],CompareTypeArr:['变量存在','等于'],
    VariableArr:['','{count}'],TrueMacro:'变量_副本_{count}',FalseMacro:'变量_副本_{会话}'})}}
  const items=[{kind:'macro',id:'live',name:'live',steps:[
    {kind:'return',value:{$var:'共享.count.字段'}},
    {kind:'variable',scope:'local',op:'set',name:'副本',value:1},
    {kind:'variable',scope:'shared',op:'set',name:'单独',value:1,disabled:true}
  ]}]
  const original=structuredClone(items)
  const p=plan(data,items,['会话','count_导入'])
  const ids=new Set([p.entries[0].item.id])
  const {macros:[caller,child],conflicts}=p.selection(ids)
  assert.deepEqual(conflicts.map(c=>c.name),['count','会话'])
  assert.deepEqual(new Set(conflicts[0].kinds),new Set(['write','delete','read']))
  assert.deepEqual(conflicts[1].kinds,['read'])
  assert.ok(conflicts.every(c=>!c.shared))
  assert.deepEqual(p.selection(new Set()).conflicts,[])
  assert.deepEqual(p.selection(new Set()).sharedNames,[])
  assert.equal(p.selection(ids).root,caller)
  assert.deepEqual(new Set(p.selection(ids).sharedNames),new Set(['count_导入3','会话_导入','count_导入2','副本']))
  const [branch,del,literal]=child.steps[0].body
  assert.equal(del.op,'delete')
  assert.equal(literal.value,'共享.count')
  assert.equal(literal.name,'count_导入2')
  function check(name){
    assert.equal(caller.steps[0].body[0].name,name)
    assert.equal(del.name,name)
    assert.equal(branch.left,'共享.'+name)
    assert.equal(branch.extra[0].right.$var,'共享.'+name)
    assert.equal(branch.then[0].value.$var,'共享.'+name)
    assert.equal(branch.then[0].name,'副本')
    assert.equal(branch.extra[0].left,'共享.会话_导入')
    assert.equal(branch.else[0].value.$var,'共享.会话_导入')
  }
  check('count_导入3')
  p.share('count',true)
  check('count')
  assert.equal(p.selection(ids).conflicts[0].shared,true)
  assert.deepEqual(new Set(p.selection(ids).sharedNames),new Set(['会话_导入','count_导入2','副本']))
  p.share('count',false)
  check('count_导入3')
  assert.deepEqual(items,original)
})

test('legacy preview rechecks live names and protects a delete-only import before confirmation',()=>{
  const data=config([old('delete','变量1')])
  data.files['variablefile.toml']={UserSettings:{
    变量1:JSON.stringify({ToggleArr:[1],VariableArr:['count'],OperaTypeArr:['删除']})}}
  const items=[{kind:'macro',id:'existing',steps:[{kind:'variable',scope:'shared',op:'set',name:'count',value:1}]}]
  const p=plan(data,items)
  const item=p.entries[0].item,ids=new Set([item.id])
  const del=item.steps.find(s=>s.op==='delete')
  assert.equal(del.name,'count_导入')
  assert.deepEqual(p.selection(ids).conflicts[0].kinds,['delete'])
  assert.equal(p.recheck(items,['other']),false)
  assert.equal(p.recheck(items,['count_导入']),true)
  assert.equal(del.name,'count_导入2')
  assert.deepEqual(p.selection(ids).sharedNames,['count_导入2'])
  assert.equal(p.recheck([],[]),true)
  assert.equal(del.name,'count')
  assert.equal(p.recheck([],['count']),true)
  assert.equal(del.name,'count_导入')
  assert.equal(p.recheck([],['count']),false)
})

test('graph reads and submacro calls stay in the detached import even for a window step requiring review',()=>{
  const rows=[old('caller','图形开始节点1'),old('child','变量_数量_5,窗口操作1',{BindWindow:'⎖Edit⎖note.exe'})]
  const data=config(rows,{宏操作1:'child'})
  data.files['graphstartnodefile.toml']={UserSettings:{图形开始节点1:'{"NodeArr":["图形节点1"]}'}}
  data.files['graphnodefile.toml']={UserSettings:{
    图形节点1:'{"CurCMD":"宏操作1","NextNodeArr":["图形节点2"]}',
    图形节点2:'{"CurCMD":"变量_副本_{数量}","NextNodeArr":[]}',
  }}
  data.files['windowmanagefile.toml']={UserSettings:{
    窗口操作1:'{"ActionType":"激活窗口","SearchValue":"{绑定窗口}"}',
  }}
  const original=structuredClone(data)
  const focus={plugin:'rmt-desktop',server:'desktop',group:'desktop',rawName:'focus_window',definition:'current'}
  let n=0
  const p=planLegacy({data,filename:'old.rmt',items:[],sharedNames:['数量'],tools:[...tools,focus],uuid:()=>String(++n)})
  const {macros:[caller,child],conflicts}=p.selection(new Set([p.entries[0].item.id]))
  assert.ok(p.entries.every(e=>e.review&&!hasExecutable(e.item.steps)))
  assert.equal(conflicts[0].shared,false)
  const [call,read]=caller.steps[0].body[0].body
  assert.equal(call.macroId,child.id)
  assert.equal(read.value.$var,'共享.数量_导入')
  assert.equal(child.steps[0].body[0].name,'数量_导入')
  assert.deepEqual(child.steps[0].body[1].args.window_id,{$window:{class:'Edit',process:'note.exe'}})
  assert.deepEqual(data,original)
})

test('incomplete and circular conversions block the full chain, with no live partial execution',()=>{
  const {entries}=plan(config([
    old('a','间隔_1,宏操作1'),old('b','宏操作2'),old('c','旧自定义指令,间隔_50'),
    old('x','宏操作3'),old('y','宏操作4'),old('ok','间隔_4')
  ],{宏操作1:'b',宏操作2:'c',宏操作3:'y',宏操作4:'x'}))
  assert.deepEqual(entries.map(e=>e.review),[true,true,true,true,true,false])
  for(const {item,warnings} of entries.slice(0,-1)){
    assert.ok(warnings.length)
    assert.equal(hasExecutable(item.steps),false)
    assert.equal(item.steps[0].disabled,true)
  }
  assert.match(entries[3].warnings.join(''),/循环/)
  assert.equal(entries[2].item.steps[0].body.at(-1).args.milliseconds,50)
})

test('legacy shortcuts remain unregistered and reserved or ambiguous bindings are not converted',()=>{
  const macro=(key,TK,extra={})=>old(key,'间隔_1',{TK,TriggerSource:'Keyboard',TriggerType:'1',...extra})
  const {entries}=plan(config([
    macro('1','!^k'),macro('2','Ctrl+Shift+f2'),macro('3','Ctrl+Alt+End'),
    macro('4','~F1'),macro('5','k',{TriggerType:'7'}),macro('6','k',{TriggerSource:'Voice'})
  ]))
  assert.deepEqual(entries.map(e=>e.item.triggers?.[0]?.key),['Ctrl+Alt+K','Ctrl+Shift+F2',undefined,undefined,undefined,undefined])
  for(const {item} of entries)assert.ok((item.triggers??[]).every(t=>!t.enabled))
  assert.ok(entries.slice(2).every(e=>e.warnings.length>0))
})

test('legacy hotkeys preserve gestures, timing thresholds and the whole foreground selector',()=>{
  const macro=(n,TK,TriggerType,HoldTime,FrontInfo)=>({
    ...old(String(n),'间隔_1',{TK,TriggerType,HoldTime}),symbol:'Normal',module:{FrontInfo}
  })
  const {entries}=plan(config([
    macro(1,'Ctrl & PgDn',1),macro(2,'Left','松开'),macro(3,'^k','3'),macro(4,'F4','开关'),
    macro(5,'Home','长按','650','草稿⎖Notepad⎖notepad.exe'),macro(6,'F8',6,500),
    macro(7,'F9',6,180),macro(8,'F10',5,30),macro(9,'F11',2,500,'❖123'),
    macro(10,'F12',1,500,'⎖⎖C:\\app.exe'),{...macro(11,'T',1),symbol:'String'},
    {...macro(12,'K',1),meta:{TK:'K',UnorderedTrigger:1}},
    {...macro(13,'F2',1),key:'SubMacro.Module1.Macro1',meta:{TK:'F2',TriggerSource:'Keyboard'}},
    {...macro(14,'F3',1),module:{Kind:'Wheel'}},
  ]))
  const rules=entries.map(e=>e.item.triggers?.[0])
  assert.deepEqual(rules.slice(0,7).map(t=>t.mode),['press','release','hold','toggle','longPress','doublePress','doublePress'])
  assert.deepEqual(rules.slice(0,3).map(t=>t.key),['Ctrl+PageDown','ArrowLeft','Ctrl+K'])
  assert.deepEqual(rules.slice(4,7).map(t=>t.thresholdMs),[650,300,180])
  assert.deepEqual(rules[4].window,{titleContains:'草稿',class:'Notepad',process:'notepad.exe'})
  assert.ok(entries[4].review&&!hasExecutable(entries[4].item.steps))
  assert.ok(rules.slice(7).every(t=>!t))
  assert.ok(rules.filter(Boolean).every(t=>t.enabled===false))
})

test('legacy schedules decode local epoch stamps, exclusive cutoffs and 1.1 calendar type numbers',()=>{
  const start=Date.UTC(2031,4,7,8,30)
  const definitions=[
    {Type:'软件启动时',DurationMode:2,Duration:5,DurationUnit:2},
    {Type:'单次',StampUnit:'ms',StartStamp:start},
    {Type:'周期触发',StampUnit:'ms',StartStamp:start,CustomInterval:'3',CustomUnit:'分钟',EndStamp:start+360000},
    {Type:3,StartStamp:start/1000,CustomInterval:4,CustomUnit:1},
    {Type:2,StartTime:'20310507083000'}, {Type:6,StartTime:'20310507083000'},
    {Type:5,StartTime:'20310507083000'}, {Type:'单次',StampUnit:'ms',StartStamp:start+1000},
    {Type:'单次',StampUnit:'ms',StartStamp:start+130}, {Type:'周期触发',StampUnit:'ms',StartStamp:start},
    {Type:2,SerialStr:'Timing90'}, {Type:'软件启动时',DurationMode:'固定时长',DurationUnit:'月',Duration:1},
    {Type:'单次',StampUnit:'ms',StartStamp:start,EndStamp:start},
  ]
  const data=config(definitions.map((_,i)=>({...old(String(i),'间隔_1',{TimingSerial:'Timing'+i}),symbol:'Timing'})))
  data.files['timingfile.ini']={UserSettings:Object.fromEntries(definitions.map((d,i)=>['Timing'+i,JSON.stringify(d)]))}
  const {entries}=plan(data)
  const rules=entries.map(e=>e.item.triggers?.[0])
  assert.deepEqual(rules.slice(0,6).map(t=>t.kind),['startup','schedule','interval','interval','interval','startup'])
  assert.equal(rules[0].maxRunSeconds,300)
  assert.deepEqual([rules[1].repeat,rules[1].date,rules[1].time],['once','2031-05-07','08:30'])
  assert.deepEqual(rules.slice(2,5).map(t=>t.seconds),[180,4,3600])
  assert.ok(rules.slice(2,5).every(t=>t.startAt===new Date(2031,4,7,8,30).getTime()))
  assert.equal(rules[2].endAt,rules[2].startAt+359000)
  assert.ok(rules.slice(6).every(t=>!t))
  assert.ok(entries.slice(6).every(e=>e.warnings.some(s=>s.includes('Timing'))))
  assert.ok(rules.filter(Boolean).every(t=>t.enabled===false))
})

test('old IDs cannot target existing macros and duplicate aliases never pick a random target',()=>{
  const {entries}=plan(config([old('a','宏操作1,宏操作2'),old('b','间隔_1',{Serial:'ambiguous'}),
    old('c','间隔_2',{Serial:'ambiguous'})],{宏操作1:'foreign',宏操作2:'ambiguous'}),
    [{kind:'macro',id:'foreign',name:'旧目标',steps:[]}])
  assert.ok(entries[0].review)
  walkSteps(entries[0].item.steps,step=>assert.notEqual(step.kind,'call'))
  assert.throws(()=>plan(config([old('a','间隔_1'),old('a','间隔_1')])),/重复/)
})

test('an empty child cannot silently turn the rest of a call chain into a failed run',()=>{
  const {entries}=plan(config([old('caller','宏操作1,间隔_1'),old('empty','间隔_0')],{宏操作1:'empty'}))
  assert.ok(entries.every(e=>e.review&&!hasExecutable(e.item.steps)))
  assert.match(entries[1].warnings.join(''),/没有可执行/)
})

test('macros containing only hooks remain available for review without running the hooks',()=>{
  const hooks=['PreMacro','PostMacro','StopMacro']
  const {entries}=plan(config(hooks.map(name=>old(name,' ',{[name]:'间隔_5'}))))
  for(const {item,warnings,review} of entries){
    assert.ok(review&&!hasExecutable(item.steps))
    assert.match(warnings.join(''),/正文/)
    assert.equal(item.steps[0].disabled,true)
    assert.match(JSON.stringify(item.steps[0].body),/间隔_5|"milliseconds":5/)
  }
})

test('legacy numeric comparisons account for writes and submacro calls on previous iterations',()=>{
  const data=config([
    old('write','变量_数量_2,循环1'),old('child','变量_数量_2,循环2'),
    old('safe','变量_数量_2,循环3'),old('single','变量_数量_2,循环4'),
    old('after','变量_数量_2,宏操作1,如果1'),old('childWrite','变量1')
  ],{宏操作1:'childWrite'})
  data.files['comparefile.toml']={UserSettings:{如果1:JSON.stringify({ToggleArr:[1],NameArr:['{数量}'],
    CompareTypeArr:['大于'],VariableArr:[1],TrueMacro:'间隔_10',FalseMacro:'间隔_20'})}}
  data.files['variablefile.toml']={UserSettings:{变量1:JSON.stringify({ToggleArr:[1],VariableArr:['数量'],
    OperaTypeArr:['字符'],CopyVariableArr:['9']})}}
  const repeat=(tail,LoopCount=2)=>JSON.stringify({LoopCount,LoopBody:'如果1,'+tail})
  data.files['loopfile.toml']={UserSettings:{循环1:repeat('变量1'),循环2:repeat('宏操作1'),
    循环3:repeat('变量_其他_1,🚫变量1'),循环4:repeat('变量1',1)}}
  const {entries}=plan(data)
  assert.deepEqual(entries.map(e=>e.review),[true,true,false,false,true,false])
  for(const entry of entries.filter(e=>e.review)){
    assert.match(entry.warnings.join(''),/数字文本/)
    assert.ok(!hasExecutable(entry.item.steps))
  }
})

test('differences in legacy case and numeric coercion keep both branches for review',()=>{
  const data=config([old('text','如果1'),old('maybe','如果2'),old('numeric','变量_数量_2,如果2')])
  const compare=(kind,other)=>JSON.stringify({ToggleArr:[1],NameArr:['{数量}'],CompareTypeArr:[kind],
    VariableArr:[other],TrueMacro:'间隔_10',FalseMacro:'间隔_20'})
  data.files['comparefile.toml']={UserSettings:{如果1:compare('不等于','abc'),如果2:compare('大于',1)}}
  const {entries}=plan(data)
  assert.deepEqual(entries.map(e=>e.review),[true,true,false])
  assert.match(entries[0].warnings.join(''),/大小写/)
  assert.match(entries[1].warnings.join(''),/数字文本/)
  for(const e of entries.slice(0,2)){
    const [branch]=e.item.steps[0].body
    assert.equal(branch.then[0].args.milliseconds,10)
    assert.equal(branch.else[0].args.milliseconds,20)
  }
})
