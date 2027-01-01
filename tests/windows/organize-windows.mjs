// Exercise the real preview, IPC, plugin and save path without sending keys.
import {createMacroStore,fixtureData,macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {copyFile,mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import {workspaceManagement} from '../helpers/workspace-management.mjs'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,root,until} from '../helpers/windows.mjs'

const port=9406
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-organize-'))
const library=path.join(createMacroStore(home),'library.json')
const png='data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII='
let app,page
const requests=async()=>(await readFile(path.join(fixtureData(home,'probe'),'calls.jsonl'),'utf8')).trim().split('\n').map(line=>JSON.parse(line))
const ui=expression=>page.eval(expression)
const el=name=>'document.querySelector("[data-role='+name+']")'
async function click(name){
  await page.wait(el(name)+'?.getClientRects().length && !'+el(name)+'.disabled')
  await ui(el(name)+'.click();true')
}
const status=text=>page.wait('document.querySelector(".mr-review-status")?.textContent.includes('+JSON.stringify(text)+')')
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
async function startDraft(sample){
  await click('macro-record')
  await page.wait(el('record-window')+'?.value==="foreground"')
  await click('record-none')
  await click('record-switch')
  // 在宏工作区构造测试步骤，只替换临时宿主返回的录制草稿。
  const events=sample??await ui(`import('https://modules.invalid/packs/plugin/steps.js').then(({recordingTools,toolNode})=>{
    const spec=recordingTools().find(s=>s.plugin==='rmt-input'&&s.rawName==='press_key')
    const field=recordingTools().find(s=>s.plugin==='rmt-uia'&&s.rawName==='set_control_value')
    const rows=['F2','F2','F7'].map((key,i)=>{
      const step=toolNode(spec,'draft')
      step.args={mode:'foreground',key,hold_ms:60,window_id:{$window:i===2?'Omitted':'PrivateWindow'}}
      return {selected:i!==2,frame:'${png}',gapMs:i?100:0,variants:[{label:'按键',step,source:'input'}]}
    })
    const step=toolNode(field,'draft')
    step.args={name:'FieldName',value:'FieldContent',window_id:{$window:'PrivateWindow'}}
    rows.push({selected:true,gapMs:200,variants:[{label:'填写控件',step,source:'text'}]})
    return rows
  })`)
  await app.main.eval(`(()=>{
    const receive=window.rmtReceive
    window.rmtReceive=msg=>{
      if(msg.value?.events&&msg.value.warnings){
        window.rmtReceive=receive
        msg.value.events=${JSON.stringify(events)}
      }
      receive(msg)
    }
    return true
  })()`)
  await click('record-start')
  await page.wait('!'+el('record-stop')+'.disabled')
}
const card=(kind,role)=>'.mr-proposal[data-kind='+kind+'] [data-role=organize-'+role+']'
async function choose(selector){
  const node='document.querySelector('+JSON.stringify(selector)+')'
  await page.wait(node+'?.getClientRects().length&&!'+node+'.disabled')
  await ui(node+'.click();true')
}
const selectEvent=index=>choose('.mr-event:nth-child('+index+') [data-role=record-selected]')
const originals=()=>ui('[...document.querySelectorAll(".mr-event .mr-action pre")].map(n=>JSON.parse(n.textContent))')
async function compare(){
  // 同一份隔离样例。采集开关只用于进入预览，不发送实际键鼠输入。
  const sample=await ui(`import('https://modules.invalid/packs/plugin/steps.js').then(({recordingTools,toolNode})=>{
    const tools=recordingTools()
    return Array.from({length:8},(_,i)=>{
      const moving=i<6,name=moving?'screen_mouse':'press_key'
      const step=toolNode(tools.find(s=>s.plugin==='rmt-input'&&s.rawName===name),'draft')
      const args=moving?{x:110+i*10,y:80}:{key:'F2',hold_ms:60}
      step.args=moving?{...args,action:'move'}:{...args,mode:'foreground',window_id:{$window:'PrivateWindow'}}
      const event={name:moving?'move_mouse':name,args,space:moving?'desktop':'window'}
      return {event,selected:true,gapMs:i?100:0,variants:[{label:moving?'屏幕移动':'按键',step,source:moving?'screen':'input'}]}
    })
  })`)
  const events=sample.map(row=>row.event)
  const sha256=createHash('sha256').update(JSON.stringify(sample)).digest('hex')
  const packages=await app.main.eval(`import('./protocol.js').then(async({request})=>
    (await request('tools.catalog')).plugins.filter(p=>['rmt-macro','rmt-macro-service','rmt-input','rmt-basic'].includes(p.name))
      .map(({name,version,stamp})=>({name,version,stamp})))`)
  const evidence={windows:os.release(),node:process.version,packages,sample:{sha256,events:events.length},
    method:'同一份录制草稿，从预览就绪至插入落盘，统计控件点击、耗时和界面错误。'}
  await ui(`import('./protocol.js').then(({runtimeEvents})=>{
    window.organizeRuns=[]
    for(const topic of ['macro.started','macro.hotkey','macro.step','macro.done'])
      runtimeEvents.addEventListener(topic,()=>organizeRuns.push(topic))
  })`)
  async function open(){
    await startDraft(sample)
    await click('record-stop')
    await page.wait('document.querySelectorAll(".mr-event").length===8')
    assert.deepEqual(await originals(),events)
  }
  async function measure(mode){
    await open()
    await ui(`(()=>{
      const dialog=document.querySelector('#macro-record'),warning=dialog.querySelector('.mt-error')
      const stats=window.organizeStats={actions:[],errors:0}
      dialog.addEventListener('click',e=>stats.actions.push(e.target.closest('[data-role]').dataset.role),true)
      new MutationObserver(()=>{if(warning.textContent)stats.errors++}).observe(warning,{childList:true,subtree:true,characterData:true})
    })()`)
    const start=performance.now()
    if(mode==='manual'){
      for(let i=1;i<=5;i++)await selectEvent(i)
    }else{
      await click('organize-local')
      await choose(card('move','accept'))
      await choose(card('key','reject'))
    }
    await click('record-insert')
    const steps=await saved(5)
    const elapsedMs=Math.round(performance.now()-start)
    const {actions,errors}=await ui('window.organizeStats')
    assert.equal(errors,0)
    assert.equal(actions.length,mode==='manual'?6:4)
    assert.deepEqual(steps.map(n=>n.rawName),['screen_mouse','wait','press_key','wait','press_key'])
    assert.deepEqual(steps[0].args,{action:'move',x:160,y:80})
    for(const i of [1,3])assert.equal(steps[i].args.milliseconds,100)
    evidence[mode]={clicks:actions.length,actions,elapsedMs,errors,steps:steps.length}
    return steps.map(({id,...step})=>step)
  }
  const manual=await measure('manual')
  await click('macro-undo')
  await saved(0)
  assert.deepEqual(await measure('assisted'),manual)
  await click('macro-menu')
  await click('macro-restore')
  const restored=await saved(15)
  assert.deepEqual(restored.filter((_,i)=>i%2===0).map(n=>n.args),sample.map(r=>r.variants[0].step.args))
  await click('macro-undo')
  await saved(5)
  await click('macro-undo')
  await saved(0)
  // 单独核对逐条决定与过期建议，避免把核对本身计入两条比较路径。
  await open()
  await click('organize-local')
  await choose(card('move','diff')+' > summary')
  const lines=role=>ui('[...document.querySelectorAll('+JSON.stringify(card('move',role)+' > li')+')].map(n=>n.innerText)')
  const before=await lines('before'),after=await lines('after')
  assert.equal(before.length,6)
  for(const [i,line] of before.entries()){
    assert.match(line,/move_mouse/)
    assert.ok(line.includes('screen_mouse')&&line.replaceAll(/\s/g,'').includes('"x":'+events[i].args.x),line)
  }
  assert.equal(after.length,1)
  assert.match(after[0],/screen_mouse/)
  assert.match(after[0],/"x"\s*:\s*160/)
  await choose(card('key','reject'))
  assert.match(await ui('document.querySelector('+JSON.stringify(card('key','reject'))+').textContent'),/撤销/)
  await choose(card('key','reject'))
  await choose(card('key','accept'))
  assert.match(await ui(el('record-insert')+'.textContent'),/整理/)
  await choose(card('key','accept'))
  assert.doesNotMatch(await ui(el('record-insert')+'.textContent'),/整理/)
  await choose(card('move','accept'))
  await selectEvent(1)
  assert.doesNotMatch(await ui(el('record-insert')+'.textContent'),/整理/)
  assert.deepEqual(await originals(),events)
  await click('record-insert')
  const raw=await saved(13)
  assert.deepEqual(raw.filter((_,i)=>i%2===0).map(n=>n.args),sample.slice(1).map(r=>r.variants[0].step.args))
  await click('macro-undo')
  await saved(0)
  evidence.restoredSteps=restored.length
  evidence.afterSelectionChange=raw.length
  // Simulate a catalogue refresh while a decision is pending. Rebuild the
  // preview against the new catalogue without touching the capture or macro.
  await open()
  await click('organize-local')
  await choose(card('move','accept'))
  await ui(`import('./protocol.js').then(async({request,runtimeEvents})=>{
    const detail=await request('tools.catalog')
    runtimeEvents.dispatchEvent(new CustomEvent('catalog',{detail}))
  })`)
  await click('record-insert')
  await click('record-recheck')
  await page.wait('!'+el('record-recheck'))
  assert.deepEqual(await originals(),events)
  assert.doesNotMatch(await ui(el('record-insert')+'.textContent'),/整理/)
  await click('record-discard')
  await click('record-confirm-discard')
  await page.wait('!document.querySelector("#macro-record")')
  await saved(0)
  evidence.staleCatalog='重新核对，原始事件未变，未插入过期建议'
  evidence.runtimeEvents=await ui('organizeRuns')
  assert.deepEqual(evidence.runtimeEvents,[])
  assert.deepEqual(await ui("import('./protocol.js').then(m=>m.request('macro.instances',{}))"),[])
  return evidence
}
try{
  assert.equal((await getTargets(port)).length,0)
  await mkdir(path.dirname(library),{recursive:true})
  await writeFile(library,JSON.stringify({version:1,items:[{kind:'macro',name:'demo',id:'demo',parent:null,steps:[]}]}))
  const plugin=path.join(home,'plugins','probe'),schema='https://agent-plugins.org/schemas/1.1.0/'
  await mkdir(plugin,{recursive:true})
  await copyFile(path.join(root,'tests','fixtures','record.mjs'),path.join(plugin,'record.mjs'))
  await writeFile(path.join(plugin,'plugin.json'),JSON.stringify({
    $schema:schema+'plugin.schema.json',name:'probe',version:'1.0.0',
    extensions:{'local.rmt.workbench':{
      requires:{capabilities:['mcp.metadata.v1']},
      toolMetadata:{'local.rmt.macro-assistance.v1':{'worker/review':{purpose:'organize'}}},
      toolAudiences:{'worker/review':['interactive']}
    }}
  }))
  await writeFile(path.join(plugin,'mcp.json'),JSON.stringify({
    $schema:schema+'mcp.schema.json',mcpServers:{worker:{type:'stdio',command:'node',args:['record.mjs']}}
  }))
  app=await launch({home,port})
  await workspaceManagement(app).toggle('probe',true)
  page=await app.main.workspace('rmt-macro')
  await page.wait('document.querySelector("[data-macro-id=demo]")')
  await ui('document.querySelector("[data-macro-id=demo]").click();true')
  const evidence=await compare()
  await startDraft()
  await ui(el('record-stop')+'.focus()')
  await key('Escape')
  await click('organize-local')
  await click('organize-accept')
  await key('Escape')
  await page.wait('document.activeElement?.dataset.role==="record-keep"')
  await key('Enter')
  await page.wait('!document.querySelector("[data-role=record-keep]")')
  assert.match(await ui(el('record-insert')+'.textContent'),/整理/)
  await ui('document.querySelector("#macro-record .dialog-title button").click();true')
  await page.wait(el('record-keep')+'?.getClientRects().length')
  await key('Escape')
  await page.wait('!document.querySelector("[data-role=record-keep]")')
  assert.match(await ui(el('record-insert')+'.textContent'),/整理/)
  await app.main.eval('window.rmtRequestClose();true')
  await page.wait(el('record-confirm-discard')+'?.getClientRects().length')
  assert.equal(await ui(el('record-confirm-discard')+'.textContent'),'丢弃并退出')
  await click('record-keep')
  await page.wait('!document.querySelector("[data-role=record-keep]")')
  assert.match(await ui(el('record-insert')+'.textContent'),/整理/)
  await click('record-discard')
  await click('record-confirm-discard')
  await page.wait('!document.querySelector("#macro-record")')
  await saved(0)
  console.log('PASS Escape stops capture, preview dismissal preserves organized actions and confirmed discard leaves the macro unchanged')
  await startDraft()
  await click('record-stop')
  await click('organize-local')
  await click('organize-accept')
  assert.match(await ui(el('record-insert')+'.textContent'),/整理/)
  await click('organize-accept')
  assert.doesNotMatch(await ui(el('record-insert')+'.textContent'),/整理/)
  const tab='[...document.querySelectorAll(".mr-modes button")].find(n=>n.textContent.includes("probe"))'
  await page.wait('!!'+tab)
  await ui(tab+'.click();true')
  await click('organize-send')
  await status('整理重复输入')
  const [first]=await requests()
  const {context}=first.arguments
  assert.deepEqual(Object.keys(first.arguments),['context'])
  assert.deepEqual(context.events.map(e=>e.window),['W1','W1','W1'])
  assert.doesNotMatch(JSON.stringify(first),/PrivateWindow|Omitted|F2|F7|image\/png|FieldName|FieldContent/)
  if(process.env.RMT_RECORD_SHOTS){
    const {result}=await app.main.send('Page.captureScreenshot',{format:'png'})
    await writeFile(path.join(root,'target','organize.png'),Buffer.from(result.data,'base64'))
  }
  await click('organize-accept')
  await click('organize-details')
  assert.equal(await ui('document.querySelectorAll(".mr-proposal").length'),0)
  // A change of events must not silently extend the previously selected scope.
  await selectEvent(3)
  assert.equal(await ui(el('organize-details')+'.checked'),false)
  await selectEvent(3)
  await click('organize-details')
  await click('organize-send')
  await status('未应用')
  const payload=JSON.stringify((await requests())[1].arguments)
  assert.match(payload,/PrivateWindow/)
  assert.match(payload,/FieldContent/)
  assert.doesNotMatch(payload,/Omitted|F7|image\/png/)
  assert.equal(await ui('document.querySelectorAll(".mr-proposal").length'),0)
  await click('organize-details')
  await click('organize-controls')
  await click('organize-send')
  await until('pending request',async()=>(await requests()).length===3)
  const selectors=JSON.stringify((await requests())[2].arguments)
  assert.match(selectors,/FieldName/)
  assert.doesNotMatch(selectors,/FieldContent|PrivateWindow|Omitted|F2|F7|image\/png/)
  await click('organize-cancel')
  await status('已取消')
  await click('organize-controls')
  await click('organize-send')
  await status('整理重复输入')
  const calls=await requests()
  assert.equal(calls.length,4)
  assert.deepEqual(calls.at(-1).arguments,{context})
  console.log('通过：本地整理、默认隐去内容、可选上下文、无效候选及取消后重试')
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
  const verified=await ui(`Promise.all([import('https://modules.invalid/packs/plugin/steps.js'),import('https://modules.invalid/packs/plugin/organize-rules.js')])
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
  assert.deepEqual(await ui('organizeRuns'),[])
  evidence.plugin={requests:calls.length,defaultRedacted:true,selectionClearedDetails:true}
  const output=path.join(root,'dist','organize')
  await mkdir(output,{recursive:true})
  await writeFile(path.join(output,'evidence.json'),JSON.stringify(evidence,null,2)+'\n')
  console.log('通过同一录制草稿的手动与本地整理比较',evidence.manual,evidence.assisted)
}catch(error){
  if(app)console.error(await ui('document.querySelector("#macro-record,#macro-pop[open]")?.innerText').catch(()=>null))
  throw error
}finally{
  await app?.close()
  assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
  assert.ok(path.basename(home).startsWith('rmt-organize-'))
  await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
}
