// Only a loopback model sees synthetic macro data. No tool calls or real input.
import {macroFile} from './plugin-data.mjs'
import assert from 'node:assert/strict'
import {mkdtemp,mkdir,readFile,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:http'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,setValue,until} from './windows.mjs'

const port=9457
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-assist-'))
const library=path.join(home,'macros','library.json')
const macro=(id,steps)=>({kind:'macro',name:id,id,parent:null,steps})
const item=macro('demo',[
  {kind:'variable',id:'first',scope:'macro',op:'set',name:'数量',value:'private-value'},
  {kind:'comment',id:'hidden',note:'private-note'}
])
const failure=macro('failed',[{kind:'return',id:'bad',value:{$var:'宏.不存在'}}])
const requests=[]
let app,answer,cancelled=false
const model=createServer(async(req,res)=>{
  const chunks=[]
  for await(const chunk of req)chunks.push(chunk)
  requests.push(JSON.parse(Buffer.concat(chunks)))
  res.writeHead(200,{'Content-Type':'text/event-stream'})
  if(!answer){
    res.on('close',()=>{cancelled=true})
    res.write(': waiting\n\n')
    return
  }
  const message={choices:[{index:0,delta:{content:JSON.stringify(answer)},finish_reason:null}]}
  res.end('data: '+JSON.stringify(message)+'\n\ndata: [DONE]\n\n')
})
const role=name=>'[data-role="'+name+'"]'
const el=name=>'document.querySelector('+JSON.stringify(role(name))+')'
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
async function click(name){
  const target=el(name)
  await wait(target+'?.getClientRects().length && !'+target+'.disabled')
  await ui(target+'.click();true')
}
async function send(text,reply){
  answer=reply
  await setValue(app.main,role('assist-text'),text)
  await click('assist-send')
}
const mode=value=>setValue(app.main,role('assist-mode'),value,'change')
const saved=async check=>until('macro saved',async()=>{
  const steps=JSON.parse(await readFile(macroFile(home,'library.json'),'utf8')).items[0].steps
  if(check(steps))return steps
})
const status=text=>wait(el('assist-status')+'?.textContent.includes('+JSON.stringify(text)+')')
const context=()=>JSON.parse(requests.at(-1).messages[1].content)

try{
  assert.equal((await getTargets(port)).length,0)
  await new Promise(resolve=>model.listen(0,'127.0.0.1',resolve))
  const base='http://127.0.0.1:'+model.address().port+'/v1'
  await mkdir(path.dirname(library))
  await writeFile(library,JSON.stringify({version:1,items:[item,failure]}))
  app=await launch({home,port})
  await ui('window.scriptErrors=[];window.addEventListener("error",e=>scriptErrors.push(e.message));true')
  await wait('!!document.querySelector("[data-macro-id=demo]")')
  await ui('document.querySelector("[data-macro-id=demo]").click();true')
  await click('macro-assist')
  await mode('inspect')
  await wait('document.querySelector(".mx-links")?.textContent.includes("宏.数量")')
  assert.equal(requests.length,0)
  await click('assist-close')
  await ui("import('./protocol.js').then(({request})=>request('ai.configure',{base:'"+base+"',model:'test',key:''}))")
  await click('macro-assist')
  await send('等一小会',{summary:'在末尾等待',steps:[{action:'rmt-basic/basic/wait',args:{milliseconds:24}}]})
  await status('在末尾等待')
  assert.equal(requests[0].tools,undefined)
  assert.equal(context().mode,'draft')
  assert.doesNotMatch(JSON.stringify(requests[0]),/private-value|private-note/)
  assert.equal((await saved(s=>s.length===2)).length,2)
  await click('assist-apply')
  await wait('!document.querySelector("#macro-pop[open]")')
  const steps=await saved(s=>s.length===3)
  assert.equal(steps[2].args.milliseconds,24)
  assert.ok(steps[2].definition)
  await click('macro-undo')
  await saved(s=>s.length===2)
  await click('macro-redo')
  await saved(s=>s.length===3)
  console.log('PASS offline links, preview, trusted action definition, append, save, undo and redo')
  await ui('document.querySelector("[data-node-id=first] [data-role=macro-expand]").dispatchEvent(new MouseEvent("click",{bubbles:true,ctrlKey:true}));true')
  await click('macro-assist')
  assert.equal(await ui(el('assist-mode')+'.value'),'edit')
  await send('改成三',{summary:'无效建议',changes:[{index:2,value:4}]})
  await status('不可修改未选中')
  assert.equal(context().steps.length,1)
  assert.doesNotMatch(JSON.stringify(requests.at(-1)),/private-value|private-note/)
  await click('assist-details')
  await send('改成三',{summary:'将值改成三',changes:[{index:1,value:3}]})
  await status('将值改成三')
  assert.equal(context().steps[0].value,'private-value')
  assert.doesNotMatch(JSON.stringify(requests.at(-1)),/private-note/)
  assert.match(await ui('document.querySelector(".mx-minus").textContent'),/private-value/)
  await click('assist-apply')
  await saved(s=>s[0].value===3)
  await click('macro-undo')
  assert.deepEqual(await saved(s=>s[0].value==='private-value'),steps)
  await click('macro-assist')
  await mode('draft')
  await send('取消测试',null)
  await until('pending model request',()=>requests.length===4)
  await click('assist-cancel')
  await until('model cancelled',()=>cancelled)
  await click('assist-close')
  console.log('PASS selected edits, invalid index rejected, private values opt-in, diffs and cancellation')
  await ui('document.querySelector("[data-macro-id=failed]").click();true')
  await click('macro-run')
  await wait(el('macro-status')+'.dataset.state==="error"||!!document.querySelector("[data-role=repair-fail]")')
  if(await ui('!!document.querySelector("[data-role=repair-fail]")'))await click('repair-fail')
  await wait(el('macro-status')+'.dataset.state==="error"')
  await click('macro-assist')
  assert.equal(await ui(el('assist-mode')+'.value'),'diagnose')
  await send('分析',{summary:'检查变量读取'})
  await status('检查变量读取')
  assert.ok(context().failure.length>0)
  assert.equal(await ui(el('assist-apply')+'.hidden'),true)
  await click('assist-close')
  console.log('PASS analysis-only diagnosis uses just the selected macro failure')
}catch(error){
  if(app)console.error(await ui('JSON.stringify({scriptErrors,title:document.querySelector("[data-role=macro-save]")?.title,opened:document.querySelector("#macro-pop")?.open,status:document.querySelector("[data-role=assist-status]")?.textContent,nodes:document.querySelectorAll(".mc-card").length,toast:document.querySelector(".toast")?.textContent})').catch(()=>{}),JSON.parse(await readFile(macroFile(home,'library.json'),'utf8')).items.map(m=>[m.name,m.steps.length]))
  if(app)console.error(await ui('document.querySelector("#macro-pop")?.textContent.slice(-310)').catch(()=>{}))
  throw error
}finally{
  model.close()
  model.closeAllConnections()
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-assist-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:200})
  }
}
