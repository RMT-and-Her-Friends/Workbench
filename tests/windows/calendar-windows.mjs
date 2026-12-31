// Real WebView2 editor, isolated library. No system input or wall-clock wait.
import {createMacroStore,macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:net'
import os from 'node:os'
import path from 'node:path'
import {launch,setValue} from '../helpers/windows.mjs'

const socket=createServer()
await new Promise((resolve,reject)=>socket.once('error',reject).listen(0,'127.0.0.1',resolve))
const {port}=socket.address()
await new Promise(resolve=>socket.close(resolve))
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-calendar-'))
const library=path.join(createMacroStore(home),'library.json')
const item={kind:'macro',id:'report',parent:null,name:'定时测试',steps:[{kind:'return',id:'ok',value:1}]}
const role=name=>'[data-role="trigger-'+name+'"]'
const el=s=>'document.querySelector('+JSON.stringify(s)+')'
const open='[data-role=macro-triggers]'
let app
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
const field=(name,value)=>setValue(app.main,role(name),value)
const read=async()=>JSON.parse(await readFile(macroFile(home,'library.json'),'utf8')).items[0].triggers[0]
async function click(s) {
  await wait(el(s)+'?.getClientRects().length && !'+el(s)+'.disabled && !'+el(s)+'.closest("[inert]")')
  await ui(el(s)+'.click();true')
}
async function save() {
  await click(role('save'))
  await wait('!document.querySelector("#macro-triggers")')
  return read()
}

try {
  await mkdir(path.dirname(library))
  await writeFile(library,JSON.stringify({version:1,items:[item]}))
  app=await launch({home,port})
  await click('[data-macro-id=report]')
  await click(open)
  await click(role('add-daily'))
  await field('repeat','weekly')
  await click(role('weekday')+':checked')
  await click(role('save'))
  await wait(el('.mt-card .mt-error')+'.textContent.includes("星期")')
  await click(role('weekday')+'[value="1"]')
  await click(role('weekday')+'[value="7"]')
  await field('time','08:30')
  await field('start-date','2099-01-01')
  await field('end-date','2098-12-31')
  await click(role('save'))
  await wait(el('.mt-card .mt-error')+'.textContent.includes("结束日期")')
  await field('end-date','2099-12-31')
  const weekly=await save()
  const base={id:weekly.id,kind:'schedule',time:'08:30',enabled:true}
  const range={startDate:'2099-01-01',endDate:'2099-12-31'}
  assert.deepEqual(weekly,{...base,...range,repeat:'weekly',weekdays:[1,7]})
  await click(open)
  assert.equal(await ui('document.querySelectorAll("[data-role=trigger-weekday]:checked").length'),2)
  await field('repeat','monthly')
  await field('day','last')
  await wait(el('.mt-preview')+'.textContent.includes("2099-01-31")')
  assert.deepEqual(await save(),{...base,...range,repeat:'monthly',day:'last'})
  await click(open)
  await field('day','31')
  await field('start-date','2099-02-01')
  await field('end-date','2099-02-28')
  await click(role('save'))
  await wait(el('.mt-error button[data-role=trigger-disable-save]')+'?.getClientRects().length')
  assert.equal((await read()).day,'last')
  await click(role('disable-save'))
  await wait('!document.querySelector("#macro-triggers")')
  const invalid=await read()
  assert.equal(invalid.enabled,false)
  assert.equal((await app.close()).code,0)
  await writeFile(macroFile(home,'library.json'),JSON.stringify({version:1,items:[{...item,triggers:[{...invalid,enabled:true}]}]}))
  app=await launch({home,port})
  await click('[data-macro-id=report]')
  await wait(el(open)+'.dataset.triggerState==="error"')
  assert.match(await ui(el(open)+'.title'),/没有匹配日期/)
  await click(open)
  await field('end-date','2099-03-31')
  await wait(el('.mt-preview')+'.textContent.includes("2099-03-31")')
  assert.equal((await save()).enabled,true)
  await wait(el(open)+'.dataset.triggerState==="ready"')
  console.log('PASS no-date save blocked, disable and save, legacy restart error and repair')
  await click(open)
  await field('repeat','once')
  await field('date','2000-02-29')
  assert.deepEqual(await save(),{...base,repeat:'once',date:'2000-02-29'})
  await wait(el(open)+'.dataset.triggerState==="expired"')
  await click(open)
  await click(role('enabled'))
  assert.equal((await save()).enabled,false)
  await wait('!'+el(open)+'.dataset.triggerState')
  console.log('PASS weekly validation, persistence, month end, expired one-shot and disabled schedule')
} finally {
  try { await app?.close() } finally {
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-calendar-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
