import assert from 'node:assert/strict'
import test from 'node:test'
import {hotkeyName,canOverlap,legacyPeers} from '../../packs/macro/hotkeys.js'
import {intervalIssue,localStamp,parseStamp,nextInterval,calendarIssue,calendarName,calendarPreview,setRepeat} from '../../packs/macro/calendar.js'

const now = new Date(2027,0,3,9,0,15)
const daily = {kind:'daily',id:'t',time:'09:00',enabled:true,args:{answer:42}}

test('legacy daily and mode changes keep fixed arguments without stale rules',()=>{
  const t = structuredClone(daily)
  assert.equal(calendarIssue(t),'')
  assert.equal(calendarName(t),'每天 09:00')
  setRepeat(t,'weekly',now)
  assert.deepEqual(t.weekdays,[7])
  t.startDate = '2027-01-20'
  t.endDate = '2027-02-01'
  setRepeat(t,'monthly',now)
  assert.equal(t.weekdays,undefined)
  assert.equal(t.day,3)
  setRepeat(t,'once',now)
  assert.deepEqual(t,{...daily,kind:'schedule',repeat:'once',date:'2027-01-20'})
  setRepeat(t,'daily',now)
  assert.deepEqual(t,{...daily,kind:'schedule',repeat:'daily'})
})

test('weekly labels include the local time and bounds',()=>{
  const t = {...daily,kind:'schedule',repeat:'weekly',weekdays:[1,7],endDate:'2027-01-04'}
  assert.equal(calendarName(t),'每周一、周日 09:00 · 至 2027-01-04')
})

test('host preview distinguishes empty, ended and scheduled',()=>{
  assert.match(calendarPreview({empty:true}),/没有匹配日期/)
  assert.match(calendarPreview({empty:false,next:null}),/已结束/)
  assert.equal(calendarPreview({next:'2028-02-29 09:00'}),'下次计划 · 2028-02-29 09:00')
})

test('invalid dates and rules cannot silently broaden a schedule',()=>{
  for (const fields of [
    {repeat:'daily',time:'24:00'}, {repeat:'once',date:'2027-02-29'}, {repeat:'once',date:'0000-01-01'},
    {repeat:'daily',startDate:'2027-12-31',endDate:'2027-01-01'}, {repeat:'daily',endDate:''},
    {repeat:'weekly',weekdays:[]}, {repeat:'weekly',weekdays:[0,1]}, {repeat:'weekly',weekdays:[2,2]},
    {repeat:'monthly',day:0}, {repeat:'monthly',day:32}, {repeat:'monthly',day:'5'},
  ]) assert.ok(calendarIssue({...daily,kind:'schedule',...fields}),JSON.stringify(fields))
})


test('fixed interval phase is stable across reloads and covers the last allowed instant',()=>{
  const startAt=parseStamp('2031-01-12T07:01:00')
  assert.equal(localStamp(startAt),'2031-01-12T07:01:00')
  assert.equal(parseStamp('2031-01-12T07:01'),startAt)
  assert.ok(Number.isNaN(parseStamp('2031-02-29T07:01')))
  const t={seconds:15,startAt,endAt:startAt+90000}
  assert.equal(intervalIssue(t),'')
  assert.equal(nextInterval(t,startAt-1),startAt)
  assert.equal(nextInterval(t,startAt+17121),startAt+30000)
  assert.equal(nextInterval(t,startAt+87600),t.endAt)
  assert.equal(nextInterval(t,t.endAt),undefined)
  assert.ok(intervalIssue({...t,startAt:NaN}))
  assert.ok(intervalIssue({...t,endAt:startAt-1000}))
  assert.equal(intervalIssue({seconds:1}),'')
})

test('shortcut names preserve old bindings and distinguish foreground scope',()=>{
  assert.equal(hotkeyName({key:'Q'}),'Q')
  assert.equal(hotkeyName({key:'Q',mode:'doublePress'}),'双击 Q')
  assert.equal(canOverlap(undefined,{title:'任意'}),true)
  assert.equal(canOverlap('A',{title:'A'}),true)
  assert.equal(canOverlap({class:'B',process:'test.exe'},{process:'TEST.exe',class:'B'}),true)
  assert.equal(canOverlap({title:'a'},{titleContains:'a'}),true)
})

test('仅预览旧版可能同时匹配的其他规则，单方确认不解锁另一方',()=>{
  const t={kind:'hotkey',enabled:true,key:'F8',id:'a',window:{process:'Notes.exe',title:'abc'}}
  const peers=legacyPeers(t,[{name:'乙',triggers:[t,
    {...t,id:'b',window:{titleContains:'b'},sharing:'reviewed'},
    {...t,id:'c',sharing:'new'},{...t,id:'d',enabled:false},
    {...t,id:'e',window:{process:'other.exe'}},{...t,id:'f',window:{titleContains:'xyz'}}]}])
  assert.deepEqual(peers,['乙 · F8 · {"titleContains":"b"}'])
})
