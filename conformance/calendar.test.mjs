import assert from 'node:assert/strict'
import test from 'node:test'
import {hotkeyName,sameScope} from '../ui/macro/hotkeys.js'
import {intervalIssue,localStamp,parseStamp,nextInterval,calendarIssue,calendarName,calendarPreview,setRepeat} from '../ui/macro/calendar.js'

const now = new Date(2027,0,3,9,0,15)
const daily = {kind:'daily',id:'t',time:'09:00',enabled:true,args:{answer:42}}

test('legacy daily and mode changes keep fixed arguments without stale rules',()=>{
  const t = structuredClone(daily)
  assert.equal(calendarIssue(t),'')
  assert.equal(calendarName(t),'每天 09:00')
  assert.equal(calendarPreview(t,now),'下次计划 · 2027-01-04 09:00')
  setRepeat(t,'weekly',now)
  assert.deepEqual(t.weekdays,[7])
  t.startDate = '2027-01-20'
  t.endDate = '2027-02-01'
  setRepeat(t,'monthly',now)
  assert.equal(t.weekdays,undefined)
  assert.equal(t.day,3)
  assert.match(calendarPreview(t,now),/没有后续计划/)
  setRepeat(t,'once',now)
  assert.deepEqual(t,{...daily,kind:'schedule',repeat:'once',date:'2027-01-20'})
  assert.equal(calendarPreview(t,now),'下次计划 · 2027-01-20 09:00')
  setRepeat(t,'daily',now)
  assert.deepEqual(t,{...daily,kind:'schedule',repeat:'daily'})
})

test('multi-weekday preview respects local time and inclusive bounds',()=>{
  const t = {...daily,kind:'schedule',repeat:'weekly',weekdays:[1,7],endDate:'2027-01-04'}
  assert.equal(calendarName(t),'每周一、周日 09:00 · 至 2027-01-04')
  assert.equal(calendarPreview(t,now),'下次计划 · 2027-01-04 09:00')
  assert.match(calendarPreview({...t,endDate:'2027-01-03'},now),/没有后续计划/)
  assert.equal(calendarPreview({...t,time:'09:01'},now),'下次计划 · 2027-01-03 09:01')
})

test('month-end differs from an unavailable fixed day and handles leap years',()=>{
  const t = {...daily,kind:'schedule',repeat:'monthly',day:31}
  const april = new Date(2027,2,31,12,0)
  assert.equal(calendarPreview(t,april),'下次计划 · 2027-05-31 09:00')
  assert.equal(calendarPreview({...t,day:'last'},april),'下次计划 · 2027-04-30 09:00')
  assert.equal(calendarPreview({...t,day:'last',startDate:'2028-02-01'},now),'下次计划 · 2028-02-29 09:00')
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
  assert.equal(sameScope(undefined,{title:'任意'}),true)
  assert.equal(sameScope('A',{title:'A'}),true)
  assert.equal(sameScope({class:'B',process:'test.exe'},{process:'TEST.exe',class:'B'}),true)
  assert.equal(sameScope({title:'a'},{titleContains:'a'}),false)
})
