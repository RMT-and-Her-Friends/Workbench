import {trustFixtureMacro} from './windows.mjs'
// Run the packaged plugins as external, opt-in plugins. No Excel installation,
// user profile, public website or installed browser extension is involved.
import assert from 'node:assert/strict'
import {once} from 'node:events'
import {existsSync} from 'node:fs'
import {cp,mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:http'
import os from 'node:os'
import path from 'node:path'
import {launch,promptMacroTools,reviewFixtureTools,root} from './windows.mjs'

const packages=path.resolve(process.env.RMT_OPTIONAL_ROOT||path.join(root,'target','debug','plugins'))
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-optional-'))
const library=path.join(home,'macros','library.json')
const workbook=path.join(home,'核对表.xlsx')
const values=[['品名','数量','已验收'],['铅笔',12,true],['纸张',3.5,false]]
const engine=process.env.BROWSER_ENGINE||'auto',mode=process.env.BROWSER_MODE||'headless'
const pages={'/one':'第一份订单','/two':'第二份订单'}
const visits=[]
const site=createServer((req,res)=>{
  if(!Object.hasOwn(pages,req.url))return res.writeHead(404).end()
  visits.push(req.url)
  res.writeHead(200,{'content-type':'text/html; charset=utf-8','cache-control':'no-store'})
  res.end('<!doctype html><title>本地演示</title><main id="order">'+pages[req.url]+'</main>')
})
const ref=name=>({$var:name})
const result=value=>({kind:'return',id:'finish',value})
const macro=(id,name,...steps)=>({id,name,kind:'macro',parent:null,steps})
const tool=(server,rawName,args,saveAs)=>({
  kind:'tool',id:rawName,plugin:'rmt-'+server,server:'rmt-'+server+'/'+server,rawName,args,saveAs
})
function fixtures(origin){
  return [
    macro('oversize','超出参数上限',
      tool('spreadsheet','write_range',{path:workbook,values:['表'.repeat(5500)]},'written')),
    macro('excel','写入再读取',
      tool('spreadsheet','write_range',{path:workbook,values},'written'),
      tool('spreadsheet','read_range',{path:workbook,sheet:ref('written.sheet')},'read'),
      result({created:ref('written.created'),values:ref('read.values')})),
    ...Object.entries(pages).map(([route,title])=>macro(route.slice(1),title,
      tool('browser','browser_open',{url:origin+route,engine,mode},'opened'),
      tool('browser','browser_tabs',{},'listing'),
      tool('browser','browser_extract',{selector:'#order',tab_id:ref('opened.tab_id')},'page'),
      result({opened:ref('opened'),listing:ref('listing'),page:ref('page')})))
  ]
}

let app
const role=name=>'[data-role="'+name+'"]'
const row=id=>'[data-macro-id="'+id+'"]'
const el=s=>'document.querySelector('+JSON.stringify(s)+')'
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr,{timeout:30000})
async function click(selector){
  const target=el(selector)
  await wait(target+'?.getClientRects().length && !'+target+'.disabled && !'+target+'.closest("[inert]")')
  await ui(target+'.click();true')
}
async function enable(){
  await click(role('tool-manage'))
  await ui(el('details'+role('plugins'))+'.open=true;true')
  for(const [name,action] of [['rmt-spreadsheet','write_range'],['rmt-browser','browser_open']]){
    const plugin='[data-plugin="'+name+'"]',button=role('plugin-enable')+plugin
    const toolInput=el('input[data-tool$="__'+action+'"]')
    await wait('!!'+el(button))
    assert.equal(await ui(el(button)+'.textContent'),'信任并启用')
    assert.equal(await ui('!!'+toolInput),false)
    await click(button)
    await wait('!!'+el(role('plugin-disable')+plugin)+' && !!'+toolInput+' && !'+el(role('tool-refresh'))+'.disabled')
  }
  await ui('document.querySelector("#tool-menu").hidePopover();true')
  await promptMacroTools(app.main,'rmt-browser')
  await promptMacroTools(app.main,'rmt-spreadsheet','write_range')
  await ui(`import('./protocol.js').then(({runtimeEvents})=>{
    window.eventsLog=[]
    runtimeEvents.addEventListener('macro.step',({detail:{ticket,id,nodeId}})=>{
      if(ticket)eventsLog.push({id,nodeId})
    })
    runtimeEvents.addEventListener('macro.repair',({detail})=>eventsLog.push({failure:detail.message}))
    runtimeEvents.addEventListener('macro.done',({detail})=>eventsLog.push(detail))
  })`)
  console.log('PASS external plugins discovered disabled, then explicitly trusted and enabled')
}
async function prompt(macroId,step,runId){
  const event=await wait('eventsLog.shift()')
  assert.equal(event.nodeId,step,JSON.stringify(event))
  if(runId)assert.equal(event.id,runId)
  await wait(el(row(macroId))+'.dataset.runState==="approval"')
  await wait('!!'+el('.mc-prompt pre'))
  return event.id
}
const reviewed=new Set()
async function begin(id,step,expected){
  await click(row(id))
  if(!reviewed.has(id)){
    await trustFixtureMacro(ui,id)
    reviewed.add(id)
  }
  await click(role('macro-run'))
  const runId=await prompt(id,step)
  assert.ok(await ui(el('.mc-prompt pre')+'.textContent.includes('+JSON.stringify(expected)+')'),expected)
  return runId
}
async function finish(runId,deny=false){
  await click(role(deny?'macro-deny':'macro-once'))
  const event=await wait('eventsLog.shift()')
  assert.equal(event.id,runId)
  if(deny){
    assert.ok(event.error&&!event.returned,JSON.stringify(event))
    return
  }
  assert.equal(event.returned,true,JSON.stringify(event))
  return JSON.parse(event.returnValue)
}
async function excel(){
  await click(row('oversize'))
  await wait('document.querySelector(".mc-card.has-issue")?.textContent.includes("16 KiB")')
  assert.equal(existsSync(workbook),false)
  assert.equal(await ui('eventsLog.length'),0)
  console.log('PASS spreadsheet UTF-8 argument limit shown before approval or execution')
  const denied=await begin('excel','write_range',path.basename(workbook))
  await finish(denied,true)
  const runId=await begin('excel','write_range',path.basename(workbook))
  assert.equal(existsSync(workbook),false,'file created without approval')
  // The default policy allows trusted read-only local tools after the approved write.
  assert.deepEqual(await finish(runId),{created:true,values})
  assert.equal((await readFile(workbook)).subarray(0,4).toString('hex'),'504b0304')
  console.log('PASS denied write has no effect, approved XLSX write, local read and typed macro return')
}
async function browsers(origin){
  await finish(await begin('one','browser_open',origin+'/one'),true)
  const ids={}
  for(const id of ['one','two']){
    ids[id]=await begin(id,'browser_open',origin+'/'+id)
    assert.equal(visits.includes('/'+id),false,'page requested without approval')
    await click(role('macro-once'))
    await prompt(id,'browser_tabs',ids[id])
    await click('.mc-console .session-view')
    await wait('document.querySelector(".session-picture img")?.naturalWidth===1280')
    assert.equal(await ui('document.querySelector(".session-picture img").naturalHeight'),720)
    await click('.session-picture button:last-child')
    await wait('!document.querySelector(".session-picture")')
  }
  assert.notEqual(ids.one,ids.two)
  assert.deepEqual(visits,['/one','/two'])
  // Hold both pages open until BOTH tab listings have completed. Serial
  // launches alone could pass with a single shared session reset at exit.
  for(const id of ['one','two']){
    await click(row(id))
    await click(role('macro-once'))
    await prompt(id,'browser_extract',ids[id])
  }
  const tabs=[]
  for(const id of ['one','two']){
    await click(row(id))
    const {opened,listing,page}=await finish(ids[id])
    const url=origin+'/'+id
    assert.equal(opened.status,200)
    assert.equal(opened.engine,engine)
    assert.equal(opened.mode,mode)
    await wait('!document.querySelector(".mc-console .session-view")')
    assert.equal(opened.url,url)
    assert.ok(opened.tab_id)
    assert.deepEqual(listing,{current:opened.tab_id,tabs:[{tab_id:opened.tab_id,url,title:'本地演示'}]})
    assert.equal(page.tab_id,opened.tab_id)
    assert.deepEqual(page.items.map(item=>item.text),[pages['/'+id]])
    tabs.push(opened.tab_id)
  }
  assert.notEqual(tabs[0],tabs[1])
  console.log('PASS denied navigation, two concurrent isolated '+engine+' '+mode+' sessions, local previews, extraction and macro returns')
}

try{
  await mkdir(path.dirname(library))
  for(const name of ['rmt-spreadsheet','rmt-browser'])
    await cp(path.join(packages,name),path.join(home,'plugins',name),{recursive:true})
  site.listen(0,'127.0.0.1')
  await once(site,'listening')
  const origin='http://127.0.0.1:'+site.address().port
  const items=fixtures(origin)
  await writeFile(library,JSON.stringify({version:1,items}))
  const probe=createServer()
  probe.listen(0,'127.0.0.1')
  await once(probe,'listening')
  const {port}=probe.address()
  await new Promise(resolve=>probe.close(resolve))
  app=await launch({home,port})
  await enable()
  for(const item of items){
    await click(row(item.id))
    await wait(el(row(item.id))+'.ariaCurrent==="true"')
    await reviewFixtureTools(app.main,item.steps.filter(step=>step.kind==='tool'))
  }
  await excel()
  await browsers(origin)
}catch(error){
  if(app)console.error(await ui('Array.from(document.querySelectorAll(".toast,.mc-prompt,.mr-fault,.server-error,[data-role=macro-status]"),item=>item.textContent.slice(0,256))').catch(()=>[]))
  throw error
}finally{
  site.close()
  site.closeAllConnections()
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-optional-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:200})
  }
}
