// Exercise the real preview, IPC, plugin and save path without sending keys.
import {fixtureData,macroFile} from './plugin-data.mjs'
import assert from 'node:assert/strict'
import {copyFile,mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:http'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,root,until,macroModule} from './windows.mjs'

const port=9406
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-organize-'))
const library=path.join(home,'macros','library.json')
const png='data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII='
const requests=[]
let app,cancelled=false
const server=createServer(async(req,res)=>{
  const parts=[]
  for await(const part of req)parts.push(part)
  const body=JSON.parse(Buffer.concat(parts))
  requests.push(body)
  res.writeHead(200,{'Content-Type':'text/event-stream'})
  if(requests.length===3){
    res.on('close',()=>{cancelled=true})
    res.write(': waiting\n\n')
    return
  }
  const id=requests.length===2?'unknown':'key-1-2'
  const content=JSON.stringify({summary:'连续按键',suggestions:[{id,reason:'模型建议'}]})
  res.end('data: '+JSON.stringify({choices:[{index:0,delta:{content},finish_reason:null}]})+'\n\ndata: [DONE]\n\n')
})
const ui=expression=>app.main.eval(expression)
const el=name=>'document.querySelector("[data-role='+name+']")'
async function click(name){
  await app.main.wait(el(name)+'?.getClientRects().length && !'+el(name)+'.disabled')
  await ui(el(name)+'.click();true')
}
const status=text=>app.main.wait('document.querySelector(".mr-review-status")?.textContent.includes('+JSON.stringify(text)+')')
const saved=async count=>until('saved '+count+' nodes',async()=>{
  const steps=JSON.parse(await readFile(macroFile(home,'library.json'),'utf8')).items[0].steps
  if(steps.length===count)return steps
})
async function key(key){
  for(const type of ['keyDown','keyUp'])await app.main.send('Input.dispatchKeyEvent',{
    type,key,code:key,windowsVirtualKeyCode:key==='Escape'?27:13,
    ...(key==='Enter'&&type==='keyDown'?{text:'\r'}:{})
  })
}
async function startDraft(){
  await click('macro-record')
  await app.main.wait(el('record-window')+'?.value==="foreground"')
  await click('record-none')
  await click('record-switch')
  // Supply deterministic events at the draft boundary. No keyboard or mouse
  // capture, model account, or screenshots of other windows are needed.
  await ui(`${macroModule('steps.js')}.then(({recordingTools,toolNode})=>{
    const spec=recordingTools().find(s=>s.plugin==='rmt-input'&&s.rawName==='press_key')
    const field=recordingTools().find(s=>s.plugin==='rmt-uia'&&s.rawName==='set_control_value')
    const receive=window.rmtReceive
    window.rmtReceive=msg=>{
      if(msg.value?.events&&msg.value.warnings){
        window.rmtReceive=receive
        msg.value.events=['F2','F2','F7'].map((key,i)=>{
          const step=toolNode(spec,'draft')
          step.args={mode:'foreground',key,hold_ms:60,window_id:{$window:i===2?'Omitted':'PrivateWindow'}}
          return {selected:i!==2,frame:'${png}',gapMs:i?100:0,variants:[{label:'按键',step,source:'input'}]}
        })
        const step=toolNode(field,'draft')
        step.args={name:'FieldName',value:'FieldContent',window_id:{$window:'PrivateWindow'}}
        msg.value.events.push({selected:true,gapMs:200,variants:[{label:'填写控件',step,source:'text'}]})
      }
      receive(msg)
    }
  })`)
  await click('record-start')
  await app.main.wait('!'+el('record-stop')+'.disabled')
}
try{
  assert.equal((await getTargets(port)).length,0)
  await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve))
  const base='http://127.0.0.1:'+server.address().port+'/v1'
  await mkdir(path.dirname(library),{recursive:true})
  await writeFile(library,JSON.stringify({version:1,items:[{kind:'macro',name:'demo',id:'demo',parent:null,steps:[]}]}))
  const plugin=path.join(home,'plugins','probe'),schema='https://agent-plugins.org/schemas/1.1.0/'
  await mkdir(plugin,{recursive:true})
  await copyFile(path.join(root,'conformance','fixtures','record.mjs'),path.join(plugin,'record.mjs'))
  await writeFile(path.join(plugin,'plugin.json'),JSON.stringify({
    $schema:schema+'plugin.schema.json',name:'probe',version:'1.0.0',
    extensions:{'local.rmt.workbench':{tools:{'worker/review':{macro:true,recording:{mode:'organize'}}}}}
  }))
  await writeFile(path.join(plugin,'mcp.json'),JSON.stringify({
    $schema:schema+'mcp.schema.json',mcpServers:{worker:{type:'stdio',command:'node',args:['record.mjs']}}
  }))
  app=await launch({home,port})
  await ui(`import('./protocol.js').then(({request})=>request('ai.configure',{base:'${base}',model:'test',key:''}))`)
  await click('tool-manage')
  await ui('document.querySelector("details[data-role=plugins]").open=true')
  await app.main.wait('document.querySelector("button[data-plugin=probe][data-role=plugin-enable]")')
  await ui('document.querySelector("button[data-plugin=probe][data-role=plugin-enable]").click();true')
  await app.main.wait('document.querySelector("button[data-plugin=probe][data-role=plugin-disable]")')
  await ui('document.querySelector("#tool-menu").hidePopover();true')
  await app.main.wait('document.querySelector("[data-macro-id=demo]")')
  await ui('document.querySelector("[data-macro-id=demo]").click();true')
  await startDraft()
  await key('Escape')
  await click('organize-local')
  await click('organize-accept')
  await key('Escape')
  await app.main.wait('document.activeElement?.dataset.role==="record-keep"')
  await key('Enter')
  await app.main.wait('!document.querySelector("[data-role=record-keep]")')
  assert.match(await ui(el('record-insert')+'.textContent'),/整理/)
  await ui('document.querySelector("#macro-record .dialog-title button").click();true')
  await app.main.wait(el('record-keep')+'?.getClientRects().length')
  await key('Escape')
  await app.main.wait('!document.querySelector("[data-role=record-keep]")')
  assert.match(await ui(el('record-insert')+'.textContent'),/整理/)
  await ui('window.rmtRequestClose()')
  assert.equal(await ui(el('record-confirm-discard')+'.textContent'),'丢弃并退出')
  await click('record-keep')
  await app.main.wait('!document.querySelector("[data-role=record-keep]")')
  assert.match(await ui(el('record-insert')+'.textContent'),/整理/)
  await click('record-discard')
  await click('record-confirm-discard')
  await app.main.wait('!document.querySelector("#macro-record")')
  await saved(0)
  console.log('PASS Escape stops capture, preview dismissal preserves organized actions and confirmed discard leaves the macro unchanged')
  await startDraft()
  await click('record-stop')
  await click('organize-local')
  await click('organize-accept')
  assert.match(await ui(el('record-insert')+'.textContent'),/整理/)
  await click('organize-accept')
  assert.doesNotMatch(await ui(el('record-insert')+'.textContent'),/整理/)
  assert.equal(requests.length,0)
  await click('organize-ai')
  await click('organize-send')
  await status('连续按键')
  const first=requests[0]
  assert.equal(first.model,'test')
  assert.equal(first.tools,undefined)
  assert.deepEqual(first.messages.map(m=>m.role),['system','user'])
  const context=JSON.parse(first.messages[1].content)
  assert.deepEqual(context.events.map(e=>e.window),['W1','W1','W1'])
  assert.doesNotMatch(JSON.stringify(first),/PrivateWindow|Omitted|F2|F7|image\/png|FieldName|FieldContent/)
  if(process.env.RMT_RECORD_SHOTS){
    const {result}=await app.main.send('Page.captureScreenshot',{format:'png'})
    await writeFile(path.join(root,'target','organize.png'),Buffer.from(result.data,'base64'))
  }
  await click('organize-accept')
  await click('organize-details')
  assert.equal(await ui('document.querySelectorAll(".mr-proposal").length'),0)
  await click('organize-frames')
  await click('organize-send')
  await status('无效候选')
  const payload=requests[1].messages[1].content
  assert.equal(payload.filter(p=>p.image_url?.url===png).length,2)
  assert.match(payload[0].text,/PrivateWindow/)
  assert.match(payload[0].text,/FieldContent/)
  assert.doesNotMatch(payload[0].text,/Omitted|F7/)
  assert.equal(await ui('document.querySelectorAll(".mr-proposal").length'),0)
  await click('organize-details')
  await click('organize-frames')
  await click('organize-controls')
  await click('organize-send')
  await until('pending request',()=>requests.length===3)
  const selectors=requests[2].messages[1].content
  assert.match(selectors,/FieldName/)
  assert.doesNotMatch(selectors,/FieldContent|PrivateWindow|Omitted|F2|F7|image\/png/)
  await click('organize-cancel')
  await status('已取消')
  await until('model disconnected',()=>cancelled)
  console.log('PASS local review, minimal model payload, opt-in frames, invalid IDs and cancellation')
  assert.equal(await ui('document.querySelectorAll(".mr-modes button").length'),4)
  await ui('document.querySelector(".mr-modes button:last-child").click();true')
  await click('organize-send')
  await status('整理重复输入')
  const call=JSON.parse(await readFile(path.join(fixtureData(home,'probe'),'calls.jsonl'),'utf8'))
  assert.deepEqual(call.arguments,{context})
  await click('organize-accept')
  await click('record-insert')
  const [merged]=await saved(3)
  assert.equal(merged.args.count,2)
  assert.equal(merged.args.interval_ms,100)
  assert.doesNotMatch(JSON.stringify(merged),/image\/png|Omitted|F7/)
  await click('macro-undo')
  await saved(0)
  await click('macro-redo')
  assert.deepEqual((await saved(3))[0],merged)
  await ui('document.querySelector("[data-role=macro-menu]").click();true')
  await click('macro-restore')
  const restored=await saved(5)
  assert.deepEqual(restored.map(n=>n.rawName),['press_key','wait','press_key','wait','set_control_value'])
  assert.equal(restored[1].args.milliseconds,100)
  assert.equal(new Set(restored.map(n=>n.id)).size,5)
  await click('macro-undo')
  assert.deepEqual((await saved(3))[0],merged)
  await click('macro-redo')
  assert.deepEqual(await saved(5),restored)
  console.log('PASS local plugin, explicit adoption, saved macro and original restoration')
  const verified=await ui(`Promise.all([${macroModule('steps.js')},${macroModule('organize-rules.js')}])
    .then(([{recordingTools,toolNode,validate},{candidates,materialize}])=>{
      const tools=recordingTools()
      let id=0
      const uuid=()=>String(++id)
      function make(name,source,args){
        const step=toolNode(tools.find(t=>t.rawName===name),uuid())
        step.args=args
        return {step,source,variants:[{step,source}]}
      }
      const focus=title=>make('focus_window','window',{window_id:{$window:title}})
      const edit=(name,value)=>make('set_control_value','text',{window_id:{$window:'A'},name,value})
      const move=x=>make('screen_mouse','screen',{action:'move',x,y:80})
      const r=[focus('A'),edit('甲','内容'),edit('乙','内容'),focus('B'),focus('A'),focus('B'),focus('A'),move(-1),move(80)]
        .map((row,i)=>({...row,index:i+1,gapMs:i===1?2200:150}))
      return candidates(r,tools).map(c=>{
        const nodes=materialize(r,[c],tools,uuid)
        return [c.kind,validate(nodes,new Map())?.msg||'ok']
      })
    })`)
  assert.deepEqual(verified,[['wait','ok'],['variable','ok'],['loop','ok'],['move','ok']])
  console.log('PASS wait, local variable, cross-window loop and desktop move validate with installed plugins')
}catch(error){
  if(app)console.error(await ui('document.querySelector("#macro-record,#macro-pop[open]")?.innerText').catch(()=>null))
  throw error
}finally{
  server.close()
  server.closeAllConnections()
  await app?.close()
  assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
  assert.ok(path.basename(home).startsWith('rmt-organize-'))
  await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
}
