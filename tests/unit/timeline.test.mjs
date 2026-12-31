import assert from 'node:assert/strict'
import test from 'node:test'
import {timelineDraft,timelineInfo,layoutTimeline} from '../../packs/macro/timeline.js'
import {stepHistory} from '../../packs/macro/history.js'

const input=(rawName,args)=>({id:rawName,kind:'tool',plugin:'rmt-input',server:'input',rawName,args})
const wait=milliseconds=>({id:'pause',kind:'tool',plugin:'rmt-basic',server:'basic',rawName:'wait',args:{milliseconds}})
const track=()=>input('input_track',{window_id:{$window:'demo'},events:[
  {at_ms:0,action:'key_down',key:'A'},
  {at_ms:20,action:'button_down',button:'left',x:10,y:20},
  {at_ms:30,action:'move',x:15,y:19},
  {at_ms:40,action:'button_up',button:'left',x:20,y:22},
  {at_ms:50,action:'key_up',key:'A'}
]})
const field=(step,key,i=0)=>timelineInfo(step,i).fields.find(f=>f.key===key)

test('detached edits stay within the original tree and undo together',()=>{
  const key=input('press_key',{key:'F2',mode:'foreground'})
  const branch={kind:'if',id:'check',left:'宏.结果',op:'eq',right:true,then:[key],else:[track()]}
  const loop={id:'loop',kind:'flow',branches:{custom:[branch]},args:{count:2}}
  const steps=[wait(100),loop,{id:'remark',kind:'comment',note:'备注'}],before=structuredClone(steps)
  const item={kind:'macro',steps}
  const history=stepHistory()
  history.watch(item)
  const model=timelineDraft(steps),[delay,flow]=model.draft
  const nested=flow.branches.custom[0],press=nested.then[0],clip=nested.else[0]
  assert.equal(model.set(delay,field(delay,'milliseconds'),0),false)
  assert.equal(model.set(delay,field(delay,'milliseconds'),10001),false)
  model.set(delay,field(delay,'milliseconds'),300)
  model.set(press,field(press,'hold_ms'),80)
  model.set(clip,field(clip,'at_ms',2),32)
  assert.equal(model.changed.size,3)
  assert.deepEqual(steps,before)
  assert.equal(model.current(),true)
  model.update()
  history.record(item)
  assert.equal(item.steps[1],loop)
  assert.equal(branch.then[0],key)
  assert.deepEqual(item.steps,model.draft)
  assert.equal(key.args.hold_ms,80)
  assert.equal(steps[0].args.milliseconds,300)
  assert.equal(branch.else[0].args.events[2].at_ms,32)
  assert.equal(model.current(),false)
  const after=structuredClone(item.steps)
  history.move(item,'undo')
  assert.deepEqual(item.steps,before)
  history.move(item,'redo')
  assert.deepEqual(item.steps,after)
})

test('bindings, drafts and similarly named external tools are preserved',()=>{
  const binding={$var:'局部.延迟'}
  for(const step of [wait(binding),{...wait(2),drafts:{milliseconds:'2e'}},
    {...wait(10),plugin:'other'}, {...track(),server:'other'}, {...track(),kind:'flow'},
    input('press_key',{key:'F1',hold_ms:binding}),input('input_track',{events:binding})]){
    const before=structuredClone(step)
    assert.deepEqual(timelineInfo(step).fields,[])
    assert.equal(timelineInfo(step).duration,undefined)
    assert.deepEqual(step,before)
  }
  const src=track()
  src.args.events[2].x=binding
  const model=timelineDraft([src]),[draft]=model.draft
  assert.equal(field(draft,'x',2),undefined)
  model.set(draft,field(draft,'at_ms',2),35)
  assert.deepEqual(draft.args.events[2].x,binding)
  assert.deepEqual(draft.args.window_id,src.args.window_id)
  src.args.events[2].at_ms=34
  assert.equal(model.current(),false)
})

test('track times allow ties but never reorder events or change another point',()=>{
  const model=timelineDraft([track()]),[step]=model.draft
  const original=structuredClone(step)
  assert.deepEqual(timelineInfo(step,1).held,[20,40])
  assert.equal(model.set(step,field(step,'at_ms',0),1),false)
  assert.equal(model.set(step,field(step,'at_ms',4),10001),false)
  assert.equal(model.set(step,field(step,'at_ms',4),10000),true)
  assert.deepEqual(timelineInfo(step,4).held,[0,10000])
  assert.equal(timelineInfo(step).duration,10000)
  const move=field(step,'at_ms',2)
  for(const t of [19,41,30.5,NaN])assert.equal(model.set(step,move,t),false)
  for(const t of [20,40])assert.equal(model.set(step,move,t),true)
  assert.equal(model.set(step,field(step,'x',2),-1),false)
  assert.equal(model.set(step,field(step,'y',2),256),true)
  original.args.events[2].y=256
  original.args.events[2].at_ms=40
  original.args.events[4].at_ms=10000
  assert.deepEqual(step,original)
  assert.deepEqual(timelineInfo(step).points.map(p=>p.i),[1,2,3])
  const screen=input('screen_track',{events:[{action:'scroll',at_ms:0,x:-20,y:0,steps:2}]})
  assert.equal(field(screen,'x').min,-2147483648)
  assert.equal(timelineInfo(screen).points[0].x,-20)
})

test('malformed and variable timestamps never fall back to editable offsets',()=>{
  for(const times of [[],[10],[0,-1],[0,4,2],[0,10001],[0,{$var:'宏.t'}],Array(513).fill(0)]){
    const step=input('screen_track',{events:times.map(at_ms=>({action:'move',at_ms,x:0,y:0}))})
    assert.equal(timelineInfo(step).duration,undefined)
    assert.deepEqual(timelineInfo(step).fields,[])
  }
  const events=Array.from({length:512},(_,i)=>({action:'move',at_ms:i,x:i,y:i}))
  assert.equal(timelineInfo(input('input_track',{events}),511).duration,511)
})

test('legacy action defaults, repeated input budget and coordinate domains',()=>{
  const model=timelineDraft([input('press_key',{count:3,key:'A',interval_ms:100})])
  const [key]=model.draft,hold=field(key,'hold_ms')
  assert.equal(timelineInfo(key).duration,200)
  model.set(key,hold,3500)
  assert.match(timelineInfo(key).error,/10 秒/)
  model.set(key,hold,0)
  assert.ok(!Object.hasOwn(key.args,'hold_ms'))
  assert.equal(model.changed.size,0)
  const drag=input('drag_mouse',{from_x:5,from_y:8,to_x:9,to_y:10})
  assert.equal(timelineInfo(drag).duration,300)
  assert.equal(field(drag,'duration_ms').min,1)
  assert.equal(field(drag,'to_y').min,0)
  assert.equal(timelineInfo(drag).points.length,2)
  const screen=input('screen_mouse',{action:'drag',x:-3,y:-2,to_x:41,to_y:52})
  assert.equal(field(screen,'duration_ms').min,0)
  assert.equal(field(screen,'x').value,-3)
  screen.args.action='move'
  assert.equal(field(screen,'duration_ms'),undefined)
  assert.equal(field(input('move_mouse',{relative:true,x:-5,y:0}),'x').value,-5)
})

test('each branch uses relative time and dynamic or disabled steps cannot imply an ETA',()=>{
  const row=(step,depth=0,disabled=false)=>({step,depth,disabled,info:timelineInfo(step)})
  const rows=[row(wait(100)),row(wait(20)),row({kind:'if'}),{depth:1},
    row(wait(300),1),row(wait(50),1),{depth:1},row(wait(30),1),row(wait(800),0,true),row(wait(30))]
  assert.equal(layoutTimeline(rows),350)
  assert.deepEqual(rows.filter(r=>r.step).map(r=>r.start),[0,100,120,0,300,0,0,0])
  assert.equal(rows[2].duration,undefined)
  assert.equal(rows[8].duration,0)
  const group={kind:'group',body:[wait(20),wait(30)]}
  const grouped=[row(wait(10)),row(group),{depth:1},...group.body.map(n=>row(n,1)),row(wait(5))]
  assert.equal(layoutTimeline(grouped),65)
  assert.equal(grouped.at(-1).start,60)
  grouped[4].info=timelineInfo(wait({$var:'宏.等待'}))
  layoutTimeline(grouped)
  assert.equal(grouped[1].duration,undefined)
  assert.equal(grouped.at(-1).start,0)
})
