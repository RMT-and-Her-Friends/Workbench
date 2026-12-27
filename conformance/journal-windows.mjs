// Real Windows UI and worker, disposable local profile, no external service.
import assert from 'node:assert/strict'
import {mkdir,mkdtemp,readFile,readdir,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {launch,root,setValue,getTargets} from './windows.mjs'

const home=await mkdtemp(path.join(os.tmpdir(),'rmt-journal-'))
const port=9412
let app
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
const role=name=>'[data-role="'+name+'"]'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
async function click(selector){
  const target=el(selector)
  await wait(target+'?.getClientRects().length && !'+target+'.disabled')
  await ui(target+'.click();true')
}
const logs=name=>click(role('journal-'+name))
const api=(method,params={})=>ui("import('./protocol.js').then(({request})=>request("+JSON.stringify('journal.'+method)+','+JSON.stringify(params)+'))')
const calc=expression=>({id:'calc',kind:'tool',plugin:'rmt-basic',server:'basic',rawName:'calculate',args:{expression}})
const macro=(id,name,...steps)=>({id,name,kind:'macro',parent:null,steps})
const source=(name,value)=>setValue(app.main,role('journal-'+name),value,'change')
const shot=async name=>{
  if(!process.env.RMT_JOURNAL_SHOTS)return
  const {result}=await app.main.send('Page.captureScreenshot',{format:'png'})
  await writeFile(path.join(root,'target',name+'.png'),Buffer.from(result.data,'base64'))
}
const select=id=>click('[data-macro-id="'+id+'"]')
const rows=el('.j-rows')
const status=el(role('macro-status'))
try{
  assert.equal((await getTargets(port)).length,0)
  await mkdir(path.join(home,'macros'))
  const items=[
    macro('demo','统计今日订单',{kind:'variable',id:'number',scope:'local',name:'数量',op:'set',value:42},
      {kind:'variable',id:'private',scope:'local',name:'备注',op:'set',value:'hidden-note-912357'},
      {kind:'inline',id:'group',title:'本地计算',args:{},body:[calc('6*7')]}),
    macro('broken','检查导入数据',calc('1/0'))
  ]
  await writeFile(path.join(home,'macros','library.json'),JSON.stringify({version:1,items}))
  app=await launch({home,port})
  assert.ok(await ui('document.querySelector("#journal").hidden'))
  assert.equal((await api('settings')).level,'info')
  await select('demo')
  await logs('toggle')
  await wait(rows+'.innerText.includes("工作台启动")')
  await logs('settings')
  await wait('document.querySelector(".j-dialog[open] details")?.getClientRects().length')
  await ui('document.querySelector(".j-dialog details").open=true')
  await source('level-macro','debug')
  await setValue(app.main,role('journal-days'),'5')
  await logs('confirm')
  await wait('!document.querySelector(".j-dialog[open]")')
  await logs('pause')
  const frozen=await ui(rows+'.innerText')
  await click(role('macro-run'))
  await wait(status+'.dataset.state==="success"')
  assert.equal(await ui(rows+'.innerText'),frozen)
  await logs('pause')
  await wait(rows+'.innerText.includes("运行完成")')
  const loaded=await api('list',{macroId:'demo'})
  assert.equal(loaded.items.filter(e=>e.level==='debug'&&e.detail.name==='variable').length,2)
  assert.ok(loaded.items.some(e=>e.source==='mcp'&&e.detail.name==='calculate'))
  assert.ok(loaded.items.some(e=>e.source==='macro'&&e.detail.nodeId==='calc'&&e.detail.macroId==='demo'))
  assert.equal(loaded.items.find(e=>e.detail.nodeId==='number').detail.value,42)
  const trace=loaded.items[0].trace
  const connected=await api('list',{trace})
  assert.ok(connected.items.some(e=>e.source==='mcp'&&e.detail.name==='calculate'))
  assert.doesNotMatch(JSON.stringify(connected),/hidden-note-912357|6\*7/)
  await click(role('macro-tasks'))
  await click(role('task-journal'))
  await wait(el(role('journal-reset'))+'?.textContent.includes("关联任务")')
  await wait(rows+'.innerText.includes("calculate")')
  await shot('journal-task')
  await logs('reset')
  await select('broken')
  await click(role('macro-run'))
  await click(role('repair-fail'))
  await wait(status+'.dataset.state==="error"')
  await wait(rows+'.innerText.includes("运行失败")')
  await shot('journal')
  await click('[data-macro-id=demo] + '+role('macro-menu'))
  await click(role('macro-journal'))
  await wait(rows+'.innerText.includes("统计今日订单")&&!'+rows+'.innerText.includes("检查导入数据")')
  await wait(el(role('journal-reset'))+'?.textContent.includes("统计今日订单")')
  assert.ok(await ui(rows+'.innerText.includes("MCP")'))
  await shot('journal-macro')
  if(process.env.RMT_JOURNAL_SHOTS){
    await app.main.send('Emulation.setDeviceMetricsOverride',{width:760,height:500,deviceScaleFactor:1,mobile:false})
    await wait('window.innerWidth===760')
    assert.ok(await ui('[...document.querySelectorAll(".j-toolbar,#journal,.nav-bottom")].every(el=>el.scrollWidth<=el.clientWidth)'))
    await shot('journal-small')
    await app.main.send('Emulation.clearDeviceMetricsOverride')
  }
  await logs('reset')
  await source('source','macro')
  await source('level','error')
  await wait('document.querySelectorAll(".j-row").length===1 && !!document.querySelector(".j-row[data-level=error]")')
  await click('.j-row summary')
  await logs('reveal')
  await wait('document.querySelector("#journal").hidden && !!document.querySelector("[data-node-id=calc] .mc-body")')
  await logs('toggle')
  await logs('export')
  await wait('document.querySelector(".j-extras").innerText.includes(".jsonl")')
  const dir=path.join(home,'exports'),files=await readdir(dir)
  const exported=(await readFile(path.join(dir,files[0]),'utf8')).trim().split('\n').map(JSON.parse)
  assert.equal(exported.length,1)
  assert.equal(exported[0].detail.nodeId,'calc')
  console.log('PASS per-macro history, task correlation, pause and resume, filtered export and jump to failed step')
  await app.close()
  app=await launch({home,port})
  assert.equal((await api('settings')).days,5)
  assert.equal((await api('settings')).sources.macro,'debug')
  await logs('toggle')
  await setValue(app.main,role('journal-search'),'今日订单')
  await wait(rows+'.innerText.includes("今日订单")&&!'+rows+'.innerText.includes("工作台启动")')
  await logs('filters')
  await source('macro','demo')
  await logs('confirm')
  await wait(el(role('journal-reset'))+'?.textContent.includes("今日订单")')
  await logs('clear')
  await click(role('journal-clear-ok'))
  await wait('!!document.querySelector(".j-empty")')
  assert.equal((await api('list',{trace})).items.length,0)
  assert.equal((await readdir(dir)).length,1)
  await api('configure',{level:'off',sources:{}})
  await select('demo')
  await click(role('macro-run'))
  await wait(status+'.dataset.state==="success"')
  assert.equal((await api('list')).items.length,0)
  console.log('PASS persisted source level, local history, search, clear preserving export, and disabled logging')
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-journal-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
