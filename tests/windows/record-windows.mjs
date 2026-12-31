// Explicitly opt in to this real-input fixture. Only its WPF receiver gets input.
import {macroWorkspace,enableMacroPlugin} from '../helpers/macro-policy.mjs'
import {createMacroStore,fixtureData,macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {execFileSync,spawn} from 'node:child_process'
import {randomUUID} from 'node:crypto'
import {copyFile,mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {createInterface} from 'node:readline'
import {getTargets,launch,promptMacroTools,root,sleep,until,setValue,trustFixtureMacro} from '../helpers/windows.mjs'

const port=9405
const temp=await mkdtemp(path.join(os.tmpdir(),'rmt-record-'))
const home=path.join(temp,'profile'),library=path.join(createMacroStore(home),'library.json')
const title='Recorder '+randomUUID(),signals=[]
const probeKeys=process.argv.includes('--probe-f8')
const previewOnly=probeKeys||process.argv.includes('--preview-only')
let fixture,app,page
async function receiver(){
  const framework=path.join(process.env.SystemRoot,'Microsoft.NET','Framework64','v4.0.30319')
  const exe=path.join(temp,'RecordReceiver.exe')
  execFileSync(path.join(framework,'csc.exe'),['/nologo','/target:winexe','/out:'+exe,
    '/lib:'+path.join(framework,'WPF'),
    '/reference:WindowsBase.dll,PresentationCore.dll,PresentationFramework.dll,System.Xaml.dll,UIAutomationTypes.dll,System.Drawing.dll',
    path.join(root,'tests','helpers','RecordReceiver.cs'),path.join(root,'tests','helpers','SandboxFocus.cs')],{windowsHide:true,timeout:15000})
  fixture=spawn(exe,previewOnly?[title,'--preview-only']:[title],{stdio:['pipe','pipe','inherit']})
  createInterface({input:fixture.stdout}).on('line',line=>signals.push(line))
  await until('WPF receiver',()=>signals.length||fixture.exitCode!==null)
  assert.equal(signals.shift(),'READY')
}
async function send(cmd){
  const start=signals.length
  fixture.stdin.write(cmd+'\n')
  const reply=await until(cmd,()=>signals.slice(start).find(s=>s.startsWith('DONE')||s.startsWith('FAIL')))
  assert.equal(reply,'DONE '+cmd)
}
const ui=expression=>page.eval(expression)
const role=name=>'[data-role='+name+']'
const el=name=>'document.querySelector("'+role(name)+'")'
async function click(name){
  await page.wait(el(name)+'?.getClientRects().length && !'+el(name)+'.disabled && !'+el(name)+'.closest("[inert]")')
  await ui(el(name)+'.click();true')
}
async function shot(stage){
  if(!process.env.RMT_RECORD_SHOTS)return
  const {result}=await app.main.send('Page.captureScreenshot',{format:'png'})
  await writeFile(path.join(root,'target','record-'+stage+'.png'),Buffer.from(result.data,'base64'))
}
async function start(events=false,content,follow=false){
  await click('macro-record')
  const select=el('record-window')
  await page.wait(select+'?.value==="foreground"')
  assert.equal(await ui(select+'.value'),'foreground')
  if(!follow){
    await click('record-refresh')
    await click('macro-once')
    const target='Array.from('+select+'.options).find(o=>o.text==='+JSON.stringify(title)+'&&!o.disabled)?.value'
    await page.wait(target)
    await setValue(page,role('record-window'),await ui(target))
  }
  assert.equal(await ui(el('record-controls')+'.checked'),true)
  assert.equal(await ui(el('record-frames')+'.checked'),false)
  if(content){
    await click('record-all')
    assert.equal(await ui('document.querySelectorAll(".mr-contents input:checked").length'),9)
    // Selecting every event source must not change how the window is matched.
    assert.deepEqual(await ui('[...document.querySelectorAll("#macro-record input[type=checkbox]:enabled:not(:checked)")].map(x=>x.dataset.role)'),['record-precise'])
    if(follow)await shot('all')
    await click('record-none')
    assert.equal(await ui('document.querySelectorAll("#macro-record input:checked").length'),0)
    assert.equal(await ui(el('record-start')+'.disabled'),true)
    for(const name of content)await click('record-'+name)
    if(content.includes('text'))await shot('content')
  }else if(events){
    assert.equal(await ui(el('record-source')+'.checked'),false)
    if(previewOnly)await click('record-none')
    await click('record-source')
  }else await click('record-frames')
  if(follow)await send('focus')
  await click('record-start')
  await page.wait(el('record-pause')+' && !'+el('record-pause')+'.disabled')
  if(!follow)await send('focus')
  await sleep(1100)
}
const waitCount=n=>page.wait('parseInt('+el('record-count')+'?.textContent)==='+n,{timeout:4500,label:'recorded '+n+' actions'})
async function run(){
  assert.equal((await getTargets(port)).length,0)
  await mkdir(path.dirname(library),{recursive:true})
  await writeFile(library,JSON.stringify({version:1,items:['demo','replay','follow'].map(id=>({kind:'macro',name:id,id,parent:null,steps:[]}))}))
  const plugin=path.join(home,'plugins','probe')
  await mkdir(plugin,{recursive:true})
  await copyFile(path.join(root,'tests','fixtures','record.mjs'),path.join(plugin,'record.mjs'))
  const schema='https://agent-plugins.org/schemas/1.1.0/'
  await writeFile(path.join(plugin,'plugin.json'),JSON.stringify({
    $schema:schema+'plugin.schema.json',name:'probe',version:'1.0.0',
    extensions:{'local.rmt.workbench':{
      requires:{capabilities:['mcp.metadata.v1']},
      toolMetadata:{'local.rmt.actions.v1':{
        'worker/observe':{macro:true,recording:{mode:'events',interval:200}},
        'worker/apply':{macro:true,recording:{mode:'map',window:title,from:'invoke_control',match:{automation_id:'TestSave'},args:{id:'mapped'}}}
      }},
      toolAudiences:{'worker/observe':['recording'],'worker/apply':['automation','recording']}
    }}
  }))
  await writeFile(path.join(plugin,'mcp.json'),JSON.stringify({
    $schema:schema+'mcp.schema.json',mcpServers:{worker:{type:'stdio',command:'node',args:['record.mjs']}}
  }))
  if(!previewOnly)await receiver()
  app=await launch({home,port})
  await enableMacroPlugin(app,'probe','observe')
  await promptMacroTools(app.main,'rmt-desktop','list_windows')
  if(!previewOnly){
    await promptMacroTools(app.main,'rmt-uia','invoke_control')
    await promptMacroTools(app.main,'rmt-desktop','focus_window')
    await promptMacroTools(app.main,'rmt-input','press_key')
  }
  page=await macroWorkspace(app)
  await page.wait('document.querySelector("[data-macro-id=demo]")')
  await ui('document.querySelector("[data-macro-id=demo]").click();true')
  if(previewOnly){
    await receiver()
    if(process.argv.includes('--wait-focus')){
      console.log('Activate test receiver: '+title)
      await sleep(18000)
    }
    if(probeKeys){
      await send('focus')
      await send('probe-f8')
      await sleep(300)
      const baseline=signals.splice(0)
      console.log('Before recording',baseline)
      await start(false,['function'])
      for(const key of ['F7','F8']){
        await send('probe-'+key.toLowerCase())
        await sleep(600)
        console.log(key,signals,await ui(el('record-count')+'.textContent'))
      }
      await click('record-stop')
      await page.wait('document.querySelector("#macro-record.mr-preview")')
      console.log(await ui('document.querySelector("#macro-record").innerText'))
      const missing=['F7','F8'].filter(key=>!signals.includes(key+' A'))
      if(missing.length)assert.fail('测试窗口未收到 '+missing.join('、')+' 按下事件。'+
        (baseline.includes('F8 A')?'录制前的 F8 已送达。':'录制开始前 F8 也未送达，无法验证录制器。'))
      await click('record-insert')
      await until('both keys saved once',async()=>{
        const steps=JSON.parse(await readFile(macroFile(home,'library.json'))).items[0].steps
        return steps.filter(s=>s.rawName==='press_key').map(s=>s.args.key).join(',')==='F7,F8'
      })
      console.log('PASS real foreground F7 and F8 delivered, recorded and saved exactly once')
      return
    }
    // Collect a real event from the isolated recording plugin, without
    // injecting global keystrokes or capturing screen contents.
    await start(true)
    await waitCount(1)
    await click('record-stop')
    await page.wait(el('record-insert')+'?.getClientRects().length')
    const summary=()=>ui('document.querySelector(".mr-summary")?.textContent')
    assert.equal(await summary(),'{"id":"new"}')
    await click('record-selected')
    for(const type of ['rawKeyDown','keyUp'])await app.main.send('Input.dispatchKeyEvent',{
      type,key:'Escape',code:'Escape',windowsVirtualKeyCode:27
    })
    await click('record-keep')
    await page.wait('!'+el('record-keep'))
    assert.equal(await summary(),'{"id":"new"}')
    assert.equal(await ui(el('record-selected')+'.checked'),true)
    await click('record-insert')
    await until('saved plugin action after cancelling discard',async()=>{
      const steps=JSON.parse(await readFile(macroFile(home,'library.json'))).items[0].steps
      return steps.length===1&&steps[0].rawName==='apply'&&steps[0].args.id==='new'
    })
    console.log('PASS live plugin event survived Escape with its selection and was inserted exactly once')
    return
  }
  await start()
  await send('click')
  await waitCount(1)
  await click('record-pause')
  await page.wait(el('record-pause')+'.textContent.includes("继续")')
  await send('skip')
  await sleep(500)
  await waitCount(1)
  await click('record-pause')
  await page.wait(el('record-pause')+'.textContent.includes("暂停")')
  await sleep(700)
  await send('keys')
  await waitCount(3)
  await send('drag')
  await waitCount(5)
  await click('record-stop')
  await page.wait(el('record-insert')+'?.getClientRects().length')
  await sleep(250)
  await shot('preview')
  const rows=await ui('[...document.querySelectorAll(".mr-event")].map(row=>({source:row.querySelector(".mr-summary")?.dataset.source,frame:!!row.querySelector("img")?.naturalWidth,checked:row.querySelector("input").checked}))')
  assert.deepEqual(rows.map(r=>r.source),['control','input','input','input','input'])
  assert.ok(rows[0].frame,'missing keyframe')
  assert.ok(rows.every(r=>r.checked))
  assert.equal(await ui(el('record-variant')+'.options[2].text'),'按坐标点击')
  assert.equal(JSON.parse(await readFile(macroFile(home,'library.json'))).items[0].steps.length,0,'preview must not change the library')
  console.log('PASS scoped click → UIA, pause, plain text excluded, shortcuts, drag, wheel and local thumbnail')
  await setValue(page,role('record-timing'),'fixed','change')
  await setValue(page,role('record-fixed'),'200')
  await click('record-insert')
  const steps=await until('saved recorded steps',async()=>{
    const steps=JSON.parse(await readFile(macroFile(home,'library.json'))).items[0].steps
    return steps.length&&steps
  })
  assert.deepEqual(steps.map(s=>s.rawName),['invoke_control','wait','press_key','wait','key_chord','wait','drag_mouse','wait','scroll_mouse'])
  assert.equal(steps[0].args.automation_id,'TestSave')
  assert.equal(steps[2].args.key,'F8')
  assert.deepEqual(steps[4].args.modifiers,['Ctrl'])
  assert.equal(steps[4].args.key,'A')
  assert.ok(steps.every((s,i)=>i%2?s.args.milliseconds===200:s.args.window_id.$window===title))
  assert.equal(new Set(steps.map(s=>s.id)).size,steps.length)
  assert.ok(!JSON.stringify(steps).includes('data:image'))
  console.log('PASS explicit insert, fixed timing, stable window and selector, no image persisted')
  await start()
  await send('skip')
  await waitCount(1)
  await click('record-discard')
  await page.wait('!document.querySelector("#macro-record")')
  assert.deepEqual(JSON.parse(await readFile(macroFile(home,'library.json'))).items[0].steps,steps)
  console.log('PASS discarded second recording leaves the saved macro unchanged')
  await ui('document.querySelector("[data-macro-id=replay]").click();true')
  await start()
  await send('click')
  await waitCount(1)
  await click('record-stop')
  await page.wait(el('record-variant')+'?.options.length===3')
  await setValue(page,role('record-variant'),'2')
  await click('organize-local')
  assert.match(await ui('document.querySelector(".mr-proposal")?.textContent'),/改用控件调用/)
  await click('organize-accept')
  await click('record-insert')
  await until('saved control step',async()=>JSON.parse(await readFile(macroFile(home,'library.json'))).items[1].steps[0]?.rawName==='invoke_control')
  const clicks=()=>signals.filter(s=>s==='CLICK').length
  const before=clicks()
  await trustFixtureMacro(ui,'replay')
  await click('macro-run')
  await click('macro-once')
  await page.wait('document.querySelector(".mc-prompt")?.textContent.includes("TestSave")')
  await click('macro-once')
  await page.wait(el('macro-status')+'.dataset.state==="success"')
  await until('replayed button',()=>clicks()>before)
  assert.equal(clicks(),before+1)
  console.log('PASS local organizer replaces coordinates with a captured control and replays once after approval')
  const data=fixtureData(home,'probe')
  const trace=()=>readFile(path.join(data,'calls.jsonl'),'utf8')
  await assert.rejects(trace(),{code:'ENOENT'})
  await start(true)
  await waitCount(1)
  await send('click')
  await waitCount(2)
  await until('pending plugin response',async()=>(await trace()).includes('"cursor":"2"'))
  await send('away')
  await sleep(500)
  await waitCount(2)
  await send('focus')
  await writeFile(path.join(data,'release'),'ok')
  await waitCount(3)
  await click('record-stop')
  await page.wait(el('record-insert')+'?.getClientRects().length')
  assert.equal(await ui(el('record-selected')+'.checked'),false)
  assert.equal(await ui('document.querySelector(".mr-summary").textContent'),'{"id":"new"}')
  assert.equal(await ui('document.querySelectorAll(".mr-summary")[2].textContent'),'{"id":"new"}')
  await setValue(page,role('record-variant'),'1','change')
  assert.equal(await ui('document.querySelectorAll(".mr-summary")[1].textContent'),'{"id":"mapped"}')
  await click('record-discard')
  await click('record-confirm-discard')
  const calls=(await trace()).trim().split('\n').map(line=>JSON.parse(line))
  assert.ok(calls.every(call=>call.name==='observe'&&Object.keys(call.arguments).join()==='cursor'))
  assert.deepEqual(calls.slice(0,3).map(call=>call.arguments.cursor),['','1','2'])
  assert.equal(calls.filter(call=>call.arguments.cursor==='').length,2)
  console.log('PASS plugin opt-in, focus isolation and cursor reset, local mapping and no plugin action execution')
  await start(false,['ordinary','text'])
  await send('click')
  await send('keys')
  await waitCount(1)
  await send('edit')
  await waitCount(2)
  await send('secret')
  await waitCount(2)
  await click('record-stop')
  await page.wait(el('record-insert')+'?.getClientRects().length')
  assert.deepEqual(await ui('[...document.querySelectorAll(".mr-summary")].map(s=>s.dataset.source)'),['input','text'])
  assert.equal(await ui('document.querySelectorAll(".mr-event img").length'),0)
  await setValue(page,role('record-timing'),'ignore','change')
  await click('record-insert')
  const selected=await until('saved text and ordinary key',async()=>{
    const steps=JSON.parse(await readFile(macroFile(home,'library.json'))).items[1].steps
    return steps.length===3&&steps
  })
  assert.equal(selected[1].rawName,'press_key')
  assert.equal(selected[1].args.key,'A')
  assert.equal(selected[2].rawName,'set_control_value')
  assert.equal(selected[2].args.automation_id,'TestText')
  assert.equal(selected[2].args.value,'若梦兔 123')
  console.log('PASS opt-in ordinary keys and Unicode text, coalesced changes, no duplicate keys, password or unchecked events')
  await start(false,['movement'])
  await send('move')
  await send('skip')
  await page.wait('parseInt('+el('record-count')+'.textContent)>0')
  await click('record-stop')
  await page.wait(el('record-insert')+'?.getClientRects().length')
  assert.ok(await ui('[...document.querySelectorAll(".mr-event")].every(row=>row.textContent.includes("移动鼠标"))'))
  await click('record-discard')
  await click('record-confirm-discard')
  console.log('PASS movement-only recording excludes keyboard input')
  await ui('document.querySelector("[data-macro-id=follow]").click();true')
  await start(false,['function','switch'],true)
  await send('skip')
  await waitCount(2)
  await send('away')
  await waitCount(4)
  await send('focus')
  await send('skip')
  await waitCount(6)
  await click('record-stop')
  await page.wait(el('record-insert')+'?.getClientRects().length')
  await shot('follow')
  await setValue(page,role('record-timing'),'ignore','change')
  await click('record-insert')
  const followed=await until('saved cross-window recording',async()=>{
    const steps=JSON.parse(await readFile(macroFile(home,'library.json'))).items[2].steps
    return steps.length&&steps
  })
  assert.deepEqual(followed.map(s=>s.rawName),Array(3).fill(['focus_window','press_key']).flat())
  assert.deepEqual(followed.map(s=>s.args.window_id.$window),[title,title,title+' other',title+' other',title,title])
  console.log('PASS default follow mode records A → B → A with independent window targets and focus steps')
  await send('ready')
  const index=signals.length
  await trustFixtureMacro(ui,'follow')
  await click('macro-run')
  // Each foreground action resolves its window again before requesting consent.
  for(const expected of followed.flatMap(step=>['list_windows',step.rawName])){
    await page.wait('document.querySelector(".mc-prompt .mc-consent:not([inert]) [data-role=macro-once]")?.getClientRects().length || '+el('macro-status')+'.dataset.state==="error"')
    assert.notEqual(await ui(el('macro-status')+'.dataset.state'),'error',await ui('document.querySelector(".mc-log").textContent'))
    assert.equal(await ui('document.querySelector(".mc-prompt strong").textContent.split(" · ").at(-1)'),expected)
    await click('macro-once')
  }
  await page.wait(el('macro-status')+'.dataset.state==="success"')
  await until('replayed switches',()=>signals.slice(index).filter(s=>s==='F8 A'||s==='F8 B').length>=3)
  assert.deepEqual(signals.slice(index).filter(s=>s==='F8 A'||s==='F8 B'),['F8 A','F8 B','F8 A'])
  console.log('PASS real foreground playback delivers F8 to A → B → A')
  await click('macro-record')
  await page.wait(el('record-window')+'?.value==="foreground"')
  await setValue(page,role('record-window'),'desktop')
  await click('record-all')
  await shot('desktop')
  await click('record-none')
  await click('record-function')
  await send('focus')
  await click('record-start')
  await page.wait(el('record-pause')+' && !'+el('record-pause')+'.disabled')
  await sleep(450)
  await send('skip')
  await waitCount(1)
  await click('record-stop')
  await page.wait(el('record-insert')+'?.getClientRects().length')
  assert.match(await ui('document.querySelector(".mr-summary").textContent'),/F8.*当前前台/)
  await click('record-discard')
  await click('record-confirm-discard')
  console.log('PASS desktop option starts without a window lookup and keeps key steps unbound')
  await start()
  await page.wait('document.querySelector("#macro-record").textContent.includes("Ctrl + Alt + End")')
  await send('emergency')
  await page.wait('document.querySelector("#macro-record.mr-preview .mt-error")?.textContent.includes("已急停")')
  assert.equal(await ui('document.querySelectorAll(".mr-event").length'),0)
  await click('record-discard')
  console.log('PASS Ctrl+Alt+End stops recording and is not included in the draft')
}
try{
  await run()
}catch(error){
  if(app&&page)console.error(signals,await ui('document.querySelector("#macro-record,.mc-prompt")?.innerText ?? document.querySelector("[data-role=macro-status]")?.innerText').catch(()=>null))
  throw error
}finally{
  if(fixture&&fixture.exitCode===null)fixture.kill()
  try{await app?.close()}finally{
    assert.equal(path.dirname(temp),path.resolve(os.tmpdir()))
    assert.ok(path.basename(temp).startsWith('rmt-record-'))
    await rm(temp,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
