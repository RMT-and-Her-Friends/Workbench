import test from 'node:test'
import assert from 'node:assert/strict'
import {candidates,materialize,proposalSteps,selected,recordingChoices} from '../../packs/macro/organize-rules.js'

const spec=(server,rawName,extra={})=>({plugin:'rmt-'+server,server,rawName,definition:'v1',
  macro:{macro:true},...extra})
const probe={readOnly:true,macro:{macro:true,trigger:{mode:'poll'},condition:{field:'found',equals:true}}}
const tools=[
  spec('basic','wait',{parameters:{properties:{milliseconds:{maximum:10000}}}}),
  spec('basic','repeat_count',{flow:{branches:{body:'重复执行'},loop:true}}),
  spec('basic','wait_condition',{flow:{probe:true,branches:{matched:'条件成立',timeout:'等待超时'}}}),
  spec('desktop','focus_window'),
  ...['move_mouse','scroll_mouse','press_key','key_chord','type_text','click_window','screen_mouse'].map(n=>spec('input',n)),
  spec('uia','find_control',probe),spec('uia','invoke_control'),spec('uia','set_control_value'),
  spec('plugin','lookup',{...probe,group:'external',macroDefinition:'v2:lookup'}),spec('plugin','press_key',{group:'external'}),
]
const uuid=(()=>{let i=0;return ()=>'step-'+(++i)})()
const variant=(server,rawName,args,source='input')=>({source,label:rawName,step:{kind:'tool',id:'draft',definition:'v1',
  plugin:'rmt-'+server,server,rawName,args:{window_id:{$window:'示例'},...args}}})
const key=(key='F2',hold_ms=60)=>variant('input','press_key',{key,hold_ms,mode:'foreground'})
const fill=(name,value)=>variant('uia','set_control_value',{name,value},'text')
const rows=(...actions)=>actions.map((v,i)=>({...v,index:i+1,gapMs:100,variants:[v]}))
const apply=(items,choices,timing='keep')=>materialize(items,choices,tools,uuid,timing)
const pick=(items,kind)=>candidates(items,tools).find(c=>c.kind===kind)

test('单项参数预览只展开所选片段，等待、条件、循环和局部变量与插入结果一致',()=>{
  const pairs=rows(key('F1'),key(),key(),key('F3'))
  pairs[1].gapMs=12500
  const wait=rows(key(),fill('标题','示例'))
  wait[1].gapMs=2200
  for(const [events,kind,start,end] of [
    [pairs,'key',1,4],
    [wait,'wait',1,3],
    [rows(key(),key('F3'),key(),key('F3')),'loop',0,1],
    [rows(key(),fill('甲','内容'),key('F3'),fill('乙','内容')),'variable',1,8]
  ]){
    const original=structuredClone(events)
    const suggestion=candidates(events,tools,['录制文本1','录制轮次1']).find(c=>c.kind===kind)
    const preview=proposalSteps(events,suggestion,tools,'keep')
    const saved=materialize(events,[suggestion],tools,()=>undefined)
    assert.deepEqual(preview,saved.slice(start,end),kind)
    assert.deepEqual(events,original)
  }
  assert.throws(()=>proposalSteps(pairs.slice(0,2),pick(pairs,'key'),tools,'keep'),/重新核对/)
})

const recordingRow=(v,gapMs,checked=true)=>({gapMs,variants:[v],choice:{value:0},check:{checked}})
const focusRow=(title,gapMs)=>recordingRow(variant('desktop','focus_window',{window_id:{$window:title}},'window'),gapMs)
const gesture=(name,gapMs,gapsWithoutGestureMs)=>({
  ...recordingRow(variant('input',name,{window_id:undefined},'screen'),gapMs,false),gapsWithoutGestureMs
})
const playback=(draft,timing)=>apply(selected(draft),[],timing).map(n=>n.args.milliseconds??n.args.window_id?.$window??n.rawName)

test('a recording plan covers each selected row once, in order, with only the approved local rewrites',()=>{
  const events=[{index:1},{index:3},{index:4},{index:5}]
  const accepted=[{id:'B',start:5,end:5},{id:'A',start:3,end:4}]
  const [b,a]=accepted
  const resolve=recording=>recordingChoices(events,accepted,{recording})
  assert.deepEqual(resolve([{index:1},a,b]),[a,b])
  for(const forged of [[a,b],[{index:1},b,a],[{index:1},a,a],[{index:1},a,{index:5}],
    [{index:1},{...a,start:2},b],[{index:1},a,{...b,args:{secret:1}}],[{index:1},a,b,{index:6}]]){
    assert.throws(()=>resolve(forged),/不符/)
  }
})

test('a cross-window gesture only consumes elapsed time while selected',()=>{
  for(const name of ['screen_mouse','screen_track']){
    const drag=gesture(name,50,[110,140])
    const draft=[focusRow('A',100),drag,focusRow('B',0),focusRow('C',20)]
    assert.deepEqual(playback(draft),['A',110,'B',160,'C'])
    assert.deepEqual(selected(draft).map(r=>r.index),[1,3,4])
    assert.deepEqual(playback(draft,'ignore'),['A','B','C'])
    assert.deepEqual(playback(draft,300),['A',300,'B',300,'C'])
    drag.check.checked=true
    assert.deepEqual(playback(draft),['A',50,name,'B',20,'C'])
    assert.deepEqual(playback(draft,300),['A',300,name,300,'B',300,'C'])
    drag.check.checked=false
    assert.deepEqual(playback(draft),['A',110,'B',160,'C'])
    draft[2].check.checked=false
    assert.deepEqual(playback(draft),['A',270,'C'])
  }
})

test('multiple windows and consecutive gestures preserve the preceding release gap',()=>{
  const first=gesture('screen_mouse',50,[110,50,90]),second=gesture('screen_track',30,[80,120])
  const draft=[focusRow('A',100),first,focusRow('B',0),focusRow('C',0),second,focusRow('D',0),focusRow('E',20)]
  assert.deepEqual(playback(draft),['A',110,'B',50,'C',170,'D',140,'E'])
  second.check.checked=true
  assert.deepEqual(playback(draft),['A',110,'B',50,'C',120,'screen_track','D',20,'E'])
  first.check.checked=true
  assert.deepEqual(playback(draft),['A',50,'screen_mouse','B','C',30,'screen_track','D',20,'E'])
  second.check.checked=false
  assert.deepEqual(playback(draft),['A',50,'screen_mouse','B','C',80,'D',140,'E'])
  assert.deepEqual(playback(draft.slice(4,6)),['D'])
})

test('older drafts still accumulate skipped gaps without assuming gesture metadata',()=>{
  const draft=[focusRow('A',100),recordingRow(key(),30,false),focusRow('B',50)]
  assert.deepEqual(playback(draft),['A',80,'B'])
})

test('without suggestions preserve the existing gap rules, selected rows and fresh IDs',()=>{
  const r=rows(key(),key())
  r[0].gapMs=7500
  r[1].index=5
  r[1].gapMs=20300
  const before=structuredClone(r)
  const result=apply(r,[])
  assert.deepEqual(result.map(n=>n.args.milliseconds??n.rawName),['press_key',10000,10000,300,'press_key'])
  assert.deepEqual(apply(r,[],250).map(n=>n.args.milliseconds??n.rawName),['press_key',250,'press_key'])
  assert.equal(materialize(r,[],[],uuid,'ignore').length,2)
  assert.equal(new Set(result.map(n=>n.id)).size,5)
  assert.ok(result.every(n=>n.id!=='draft'))
  result[0].args.window_id.$window='已修改'
  assert.deepEqual(r,before)
  assert.deepEqual(candidates(r,tools),[])
})

test('key suggestions respect timing, hold variation and native count and duration limits',()=>{
  const r=rows(key(),key('F2',80),key('F2',70))
  r[2].gapMs=200
  const before=structuredClone(r)
  const [c]=candidates(r,tools)
  assert.deepEqual([c.id,c.start,c.end],['key-1-3',1,3])
  assert.deepEqual(apply(r,[c])[0].args,{...r[0].step.args,hold_ms:70,interval_ms:150,count:3})
  assert.equal(apply(r,[c],300)[0].args.interval_ms,300)
  assert.equal(apply(r,[c],'ignore')[0].args.interval_ms,0)
  assert.deepEqual(r,before)
  assert.deepEqual(candidates(r,tools,[],1500),[])
  assert.deepEqual(candidates(rows(key('A',5000),key('A',5000)),tools),[])
  assert.deepEqual(candidates(rows(...Array.from({length:35},()=>key())),tools).map(c=>c.id),['key-1-32','key-33-35'])
})

test('do not infer input text, combine windows, or trust a third-party tool name',()=>{
  const different=rows(key('A'),key('B'))
  const switched=rows(key(),key())
  switched[1].step.args.window_id.$window='其他'
  const unbound=rows(key(),key())
  for(const r of unbound)delete r.step.args.window_id
  const plugin=variant('plugin','press_key',{key:'F2'},'plugin')
  const stale=rows(key(),key())
  stale[1].step.definition='v0'
  for(const input of [different,switched,unbound,rows(plugin,plugin),stale])assert.deepEqual(candidates(input,tools),[])
})

test('only compact absolute moves and same-direction wheel ticks at the same point',()=>{
  const move=(x,relative=false)=>variant('input','move_mouse',{x,y:0,relative})
  const wheel=(steps,x=20)=>variant('input','scroll_mouse',{steps,x,y:15,axis:'vertical'})
  const r=rows(move(3),move(5),wheel(-1),wheel(-2),wheel(1),wheel(1,21))
  const choices=candidates(r,tools)
  assert.deepEqual(choices.map(c=>c.id),['move-1-2','wheel-3-4'])
  assert.deepEqual(apply(r,choices,'ignore').map(n=>n.args.steps??n.args.x),[5,-3,1,1])
  assert.deepEqual(candidates(rows(move(3,true),move(4,true),wheel(100),wheel(1)),tools),[])
})

test('repeated phrases preserve first-round timing without a trailing wait',()=>{
  const r=rows(key('A'),key('B'),key('A',70),key('B',75),key('X'))
  r[2].gapMs=400
  const c=pick(r,'loop')
  const [loop,wait,last]=apply(r,[c])
  assert.equal(loop.rawName,'repeat_count')
  assert.equal(loop.args.count,2)
  assert.equal(last.args.key,'X')
  assert.equal(wait.args.milliseconds,100)
  const [a,pause,b,between]=loop.branches.body
  assert.deepEqual([a.args.key,pause.args.milliseconds,b.args.key],['A',100,'B'])
  assert.deepEqual([between.kind,between.left,between.op,between.right],['if',loop.itemAs,'lt',2])
  assert.equal(between.then[0].args.milliseconds,400)
  assert.equal(new Set([loop,a,pause,b,between,between.then[0],wait,last].map(n=>n.id)).size,8)
  assert.equal(apply(r,[c],'ignore')[0].branches.body.length,2)
  assert.deepEqual(candidates(r,tools.filter(s=>!s.flow)),[])
  r[3].step.args.window_id.$window='其他'
  assert.deepEqual(candidates(r,tools),[])
})

test('desktop moves and scrolls stay in screen coordinates and loops keep screen actions',()=>{
  const screen=(action,x,extra={})=>variant('input','screen_mouse',{window_id:undefined,action,x,y:10,...extra},'screen')
  const move=x=>screen('move',x)
  const wheel=steps=>screen('scroll',-50,{steps,axis:'horizontal'})
  const r=rows(move(-10),move(-20),wheel(1),wheel(3))
  const suggestions=candidates(r,tools)
  assert.deepEqual(suggestions.map(s=>s.id),['move-1-2','wheel-3-4'])
  const [a,b]=apply(r,suggestions,'ignore')
  assert.equal(a.rawName,'screen_mouse')
  assert.equal(a.args.x,-20)
  assert.deepEqual(b.args,{...wheel(4).step.args})
  const phrase=rows(move(-10),wheel(1),move(-10),wheel(1))
  const [loop]=apply(phrase,[pick(phrase,'loop')],'ignore')
  assert.deepEqual(loop.branches.body.map(n=>n.args.action),['move','scroll'])
})

test('a loop can preserve complete focus changes and foreground keys without combining targets',()=>{
  const focus=title=>variant('desktop','focus_window',{window_id:{$window:title}},'window')
  const foreground=()=>variant('input','press_key',{window_id:undefined,key:'F2'})
  const oneRound=()=>[focus('甲'),foreground(),focus('乙'),foreground()]
  const r=rows(...oneRound(),...oneRound())
  const choices=candidates(r,tools,['录制轮次1','局部.录制轮次2'])
  assert.deepEqual(choices.map(c=>c.id),['loop-1-8'])
  const [loop]=apply(r,choices)
  assert.equal(loop.itemAs,'录制轮次3')
  assert.equal(loop.branches.body.at(-1).left,loop.itemAs)
  const actions=loop.branches.body.filter(n=>n.kind==='tool'&&n.rawName!=='wait')
  assert.deepEqual(actions.map(n=>n.args.window_id?.$window??n.args.key),['甲','F2','乙','F2'])
  r[6]= {...focus('丙'),index:7,gapMs:100}
  assert.deepEqual(candidates(r,tools),[])
})

test('only use a recorded callable control alternative with a matching live definition',()=>{
  const r=rows(variant('input','click_window',{button:'left',x:12,y:34}))
  const control=variant('uia','invoke_control',{automation_id:'ok'},'control')
  r[0].variants.push(control)
  const c=pick(r,'control')
  const [n]=apply(r,[c])
  assert.equal(n.rawName,'invoke_control')
  assert.deepEqual(n.args,control.step.args)
  assert.deepEqual(candidates(r,tools.filter(s=>s.rawName!=='invoke_control')),[])
  control.step.args.window_id.$window='其他'
  assert.deepEqual(candidates(r,tools),[])
})

test('condition waits use the selector only, then attempt the original action exactly once',()=>{
  const r=rows(key(),fill('账户','不发送给检测工具'))
  r[1].gapMs=2500
  const c=pick(r,'wait')
  const [first,flow,action]=apply(r,[c])
  assert.equal(flow.rawName,'wait_condition')
  assert.equal(flow.args.timeout_ms,2500)
  assert.deepEqual(flow.branches,{matched:[],timeout:[]})
  assert.equal(flow.probe.rawName,'find_control')
  assert.deepEqual(flow.probe.args,{window_id:{$window:'示例'},name:'账户'})
  assert.equal(action.args.value,'不发送给检测工具')
  assert.equal(new Set([first,flow,flow.probe,action].map(n=>n.id)).size,4)
  assert.deepEqual(candidates(r,tools,[],'ignore'),[])
  assert.deepEqual(candidates(r,tools.map(s=>({...s,readOnly:false}))),[])
})

test('literal input is concatenated while complete edits keep the final value only',()=>{
  const type=text=>variant('input','type_text',{text})
  const r=rows(type('早'),type('上好'),fill('内容','a'),fill('内容','ab'),fill('备注','c'))
  const choices=candidates(r,tools)
  assert.deepEqual(choices.map(c=>c.id),['text-1-2','text-3-4'])
  assert.deepEqual(apply(r,choices,'ignore').map(n=>n.args.text??n.args.value),['早上好','ab','c'])
  assert.deepEqual(candidates(rows(type('甲'.repeat(512)),type('乙')),tools),[])
})

test('reuse literal values in a fresh local variable, preserving intervening steps and timing',()=>{
  const r=rows(fill('姓名','小明'),key('Tab'),fill('签名','小明'))
  const [c]=candidates(r,tools,['局部.录制文本1','录制文本2'])
  assert.equal(c.kind,'variable')
  const [v,a,wait,b,second,d]=apply(r,[c])
  assert.deepEqual([v.kind,v.name,v.scope,v.op,v.value],['variable','录制文本3','local','set','小明'])
  assert.equal(a.args.value.$var,'局部.录制文本3')
  assert.equal(wait.args.milliseconds,100)
  assert.equal(b.args.key,'Tab')
  assert.equal(second.args.milliseconds,100)
  assert.equal(d.args.value.$var,'局部.录制文本3')
  assert.deepEqual(candidates(rows(fill('姓名',''),fill('签名','')),tools),[])
})

test('local and external proposals cannot extract text behind a definite or conditional 局部 result',()=>{
  const r=rows(fill('姓名','小明'),fill('姓名','小明'))
  const choice=pick(r,'variable')
  const save={kind:'tool',saveAs:'局部',args:{}}
  const inline={kind:'inline',args:{},body:[save]}
  const fork=(then,otherwise=[])=>({kind:'if',then,else:otherwise})
  for(const steps of [[save],[fork([save])],[{kind:'group',body:[save]}],[{...inline,saveAs:'局部'}]]){
    const offers=candidates(r,tools,[],'keep',steps)
    assert.deepEqual(offers.map(c=>c.kind),['text'])
    assert.throws(()=>materialize(r,[choice],tools,uuid,'keep',steps),/重新选择/)
    assert.equal(materialize(r,[],tools,uuid,'keep',steps)[0].args.value,'小明')
  }
  for(const steps of [[inline],[{...save,disabled:true}],[fork([save,{kind:'return'}])],
    [{kind:'flow',itemAs:'局部',branches:{body:[save]}}],[{kind:'variable',scope:'local',op:'set',name:'局部'}]]){
    assert.ok(candidates(r,tools,[],'keep',steps).some(c=>c.kind==='variable'))
    const nodes=materialize(r,[choice],tools,uuid,'keep',steps)
    assert.equal(nodes[1].args.value.$var,'局部.录制文本1')
  }
})

test('a saved result in recorded rows only shadows subsequent text extraction',()=>{
  const r=rows(fill('姓名','甲'),fill('签名','甲'),key(),fill('姓名','乙'),fill('签名','乙'))
  r[2].step.saveAs='局部'
  assert.deepEqual(candidates(r,tools).filter(c=>c.kind==='variable').map(c=>c.id),['variable-1-2'])
})

test('retry only declared read-only probes and never retry writes or trust arbitrary replacement data',()=>{
  const r=rows(variant('plugin','lookup',{},'plugin'),fill('内容','abc'),key())
  assert.deepEqual(candidates(r,tools),[])
  r[0].step.definition='v2:lookup'
  const [c]=candidates(r,tools)
  assert.equal(c.id,'retry-1-1')
  const [a,b,d]=apply(r,[{...c,steps:42,kind:'wheel'}],'ignore')
  assert.deepEqual(a.failure,{retries:2,delayMs:500})
  assert.equal(b.failure,undefined)
  assert.equal(d.failure,undefined)
  assert.throws(()=>apply(r,[{id:'retry-2-2'}]),/重新选择/)
  assert.deepEqual(candidates(r,tools.map(s=>({...s,readOnly:false}))),[])
})

test('keep identifiers and titles free of recording data and reject overlapping rewrites',()=>{
  const r=rows(fill('敏感字段','敏感内容'),fill('敏感字段','敏感内容'))
  const choices=candidates(r,tools)
  assert.equal(choices.length,2)
  for(const {id,title} of choices){
    assert.match(id,/^[a-z]+-\d+-\d+$/)
    assert.doesNotMatch(title,/敏感/)
  }
  assert.throws(()=>apply(r,choices),/重新选择/)
})
