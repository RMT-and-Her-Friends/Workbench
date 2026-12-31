// Real Windows hotkeys, MCP calculation and image matching in a temporary profile.
// No model or user files. Run with the desktop unlocked and modifier keys released.
import {createMacroStore,macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {execFileSync,spawn} from 'node:child_process'
import {randomUUID} from 'node:crypto'
import {once} from 'node:events'
import {mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {createInterface} from 'node:readline'
import {policySource,getTargets,launch,nativeWindow,replaceTestFrame,root,setValue,sleep,startProcess,until} from '../helpers/windows.mjs'

const temp=await mkdtemp(path.join(os.tmpdir(),'rmt-triggers-'))
const home=path.join(temp,'profile'),library=path.join(createMacroStore(home),'library.json')
const output=path.join(root,'dist','screenshots'),port=9386
const sender=path.join(temp,'Hotkey.exe')
const compiler=path.join(process.env.SystemRoot,'Microsoft.NET','Framework64','v4.0.30319','csc.exe')
const title='RMT Trigger '+randomUUID().slice(0,12)
const tool=(rawName,args)=>({id:rawName,kind:'tool',plugin:'rmt-basic',server:'basic',rawName,args})
const items=[
  {id:'keys',kind:'macro',name:'快捷键测试',steps:[
    tool('wait',{milliseconds:2600}),tool('calculate',{expression:'27 * 31'})]},
  {id:'image',kind:'macro',name:'图片出现',steps:[tool('calculate',{expression:'34 * 13'})]},
  {id:'timer',kind:'macro',name:'定时运行',steps:[tool('calculate',{expression:'14 * 17'})]},
  {id:'input',kind:'macro',name:'后台按键',triggers:[{id:'send',kind:'hotkey',key:'Ctrl+Alt+F8',enabled:false}],
    steps:[{id:'press',kind:'tool',plugin:'rmt-input',server:'input',rawName:'press_key',
      args:{window_id:{$window:title},key:'J',mode:'background',backend:'window_message',hold_ms:100}}]},
]
let app,page
const ui=expr=>page.eval(expr)
const wait=expr=>page.wait(expr)
const role=name=>'[data-role="'+name+'"]'
const row=id=>'[data-macro-id="'+id+'"]'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const state=(id,value)=>wait(el(row(id))+'?.dataset.triggerState==='+JSON.stringify(value))
async function click(name,selector=role(name)) {
  const target=el(selector)
  await wait(target+'?.getClientRects().length && !'+target+'.disabled && !'+target+'.closest("[inert]")')
  await ui(target+'.click();true')
}
async function shot(name){
  await sleep(150)
  const {result}=await app.main.send('Page.captureScreenshot',{format:'png'})
  await writeFile(path.join(output,'macro-trigger-'+name+'.png'),Buffer.from(result.data,'base64'))
}
async function edit(id){
  await click(id,row(id))
  await click('macro-triggers')
}
async function save(){
  await click('trigger-save')
  await wait('!document.querySelector("#macro-triggers[open]")')
}
async function start(){
  assert.equal((await getTargets(port)).length,0)
  app=await launch({home,port})
  page=await app.main.workspace('rmt-macro')
  await ui(`import('./protocol.js').then(({runtimeEvents})=>{
    window.runs={armed:[],results:[],done:[]}
    runtimeEvents.addEventListener('macro.hotkey',({detail})=>runs.armed.push(detail))
    runtimeEvents.addEventListener('macro.done',({detail})=>runs.done.push(detail))
    runtimeEvents.addEventListener('macro.step',({detail})=>{
      if(detail.step.name==='calculate' && detail.step.state==='success')
        runs.results.push(JSON.parse(detail.result).value)
    })
  })`)
  await wait('!!document.querySelector("[data-macro-tool=calculate]")')
}

// Confirm Windows also reports the chord as claimed before sending a single
// atomic batch of down and up events. Never send the chord if registration failed.
async function prepareSender(){
  const source=path.join(temp,'Hotkey.cs')
  await writeFile(source,`
using System;
using System.Runtime.InteropServices;
class Hotkey {
  [StructLayout(LayoutKind.Explicit,Size=40)]
  struct Input {
    [FieldOffset(0)] public uint type;
    [FieldOffset(8)] public ushort key;
    [FieldOffset(12)] public uint flags;
  }
  [DllImport("user32.dll",SetLastError=true)] static extern bool RegisterHotKey(IntPtr hwnd,int id,uint mods,uint key);
  [DllImport("user32.dll")] static extern bool UnregisterHotKey(IntPtr hwnd,int id);
  [DllImport("user32.dll")] static extern short GetAsyncKeyState(int key);
  [DllImport("user32.dll")] static extern uint SendInput(uint count,Input[] input,int size);
  [DllImport("user32.dll")] static extern void keybd_event(byte key,byte scan,uint flags,UIntPtr extra);
  static int Main(string[] args) {
    ushort key=args[0]=="End" ? (ushort)0x23 : (ushort)0x77;
    if(RegisterHotKey(IntPtr.Zero,1,3,key)){ UnregisterHotKey(IntPtr.Zero,1); return 1; }
    if(Marshal.GetLastWin32Error()!=1409) return 2;
    foreach(int k in new int[]{16,17,18,91,92,key}) if(GetAsyncKeyState(k)<0) return 3;
    var keys=new ushort[]{17,18,key,key,18,17};
    var batch=new Input[6];
    for(int i=0;i<6;i++) batch[i]=new Input{type=1,key=keys[i],flags=(uint)((i>=3?2:0)|(keys[i]==0x23?1:0))};
    uint n=SendInput(6,batch,40);
    if(n==6) return 0;
    if(n>0) for(int i=3;i<6;i++) keybd_event((byte)keys[i],0,batch[i].flags,UIntPtr.Zero);
    return 4;
  }
}`)
  execFileSync(compiler,['/nologo','/platform:x64','/out:'+sender,source],{windowsHide:true,timeout:15000})
}
async function press(key,owner='keys'){
  if(key==='End') assert.equal(await ui('runs.armed.at(-1)?.enabled'),true,'emergency key not registered')
  else await state(owner,'ready')
  assert.equal(app.child.exitCode,null)
  execFileSync(sender,[key],{windowsHide:true,timeout:5000})
}
async function hotkeys(){
  await edit('keys')
  await click('trigger-add-hotkey')
  for(const mod of ['ctrl','alt','shift']){
    const name='trigger-'+mod
    if(await ui(el(role(name))+'.checked')!==(mod!=='shift'))await click(name)
  }
  await setValue(page,role('trigger-key'),'End')
  await click('trigger-save')
  await wait('document.querySelector("#macro-triggers[open] .mt-error")?.textContent.includes("Ctrl+Alt+End")')
  await setValue(page,role('trigger-key'),'F8')
  await shot('hotkey')
  await save()
  await state('keys','ready')
  const [saved]=JSON.parse(await readFile(macroFile(home,'library.json'),'utf8')).items[0].triggers
  assert.ok(saved.enabled && saved.kind==='hotkey' && saved.key==='Ctrl+Alt+F8')
  assert.equal((await app.close())?.code,0)
  app=undefined
  await start()
  await state('keys','ready')
  await app.main.eval('document.querySelector(\'.window-close[title="隐藏到系统托盘"]\').click();true')
  await until('hide to tray',()=>nativeWindow(app)==='hidden')
  await press('F8')
  await wait('runs.armed.length===1')
  await press('F8')
  await wait('runs.done.length===1')
  await sleep(400)
  assert.equal(await ui('runs.armed.length'),1,'duplicate start queued while running')
  assert.deepEqual(await ui('runs.results'),[837])
  assert.equal(nativeWindow(app),'hidden')
  const wake=startProcess({home,port:port+1})
  try {
    await until('launcher exits',()=>wake.child.exitCode!==null,8000)
    assert.equal(wake.child.exitCode,0)
  } finally {if(wake.child.exitCode===null)wake.child.kill()}
  await until('restored from tray',()=>nativeWindow(app)==='visible')
  console.log('PASS configured global hotkey, restart, tray result 837, duplicate ignored')

  await press('F8')
  await wait('runs.armed.length===2')
  await click('macro-live')
  await click('macro-stop')
  await wait('runs.done[1]?.cancelled')
  await press('F8')
  await wait('runs.armed.length===3')
  await press('End')
  await wait('runs.done[2]?.cancelled')
  await state('keys','paused')
  await shot('paused')
  await click('macro-resume')
  await state('keys','ready')
  await press('F8')
  await wait('runs.done.length===4')
  assert.deepEqual(await ui('runs.results'),[837,837])
  console.log('PASS live run, normal stop, emergency pause and explicit resume')
}
async function backgroundInput(){
  const exe=path.join(temp,'MacroReceiver.exe')
  execFileSync(compiler,['/nologo','/target:winexe','/out:'+exe,path.join(root,'tests','helpers','MacroReceiver.cs')],
    {windowsHide:true,timeout:15000})
  const receiver=spawn(exe,[title,path.join(temp,'target.png'),path.join(temp,'other.png')],{stdio:['ignore','pipe','inherit']})
  const messages=[]
  createInterface({input:receiver.stdout}).on('line',line=>messages.push(line))
  try {
    await until('background receiver ready',()=>messages[0]==='READY')
    for(const id of ['keys','input']){
      await edit(id)
      await click('trigger-enabled')
      await save()
    }
    await click('keys',row('keys'))
    await press('F8','input')
    await click('macro-live')
    const prompt=el('.mc-prompt')+'.textContent'
    await wait(prompt+'.includes("list_windows")')
    await click('macro-once')
    await wait(prompt+'.includes("press_key")')
    const preview=await ui(prompt)
    assert.ok(preview.includes('后台 · window_message') && preview.includes(title),preview)
    await sleep(200)
    assert.deepEqual(messages,['READY'],'input sent before approval')
    await click('macro-once')
    await wait(el(role('macro-status'))+'.dataset.state==="success"')
    await until('J released in background',()=>messages.some(line=>line.includes(' 257 74 ')))
    assert.deepEqual(messages.slice(1).map(s=>s.split(' ').slice(1,3)),[['256','74'],['257','74']])
    console.log('PASS rebound Ctrl+Alt+F8 from another macro, approved window lookup then input, background J down and up')
    await edit('image')
    await click('trigger-add-poll')
    await setValue(page,role('trigger-tool'),'find_image')
    await click('window picker','#macro-triggers [data-param=window_id]+.mf-pick')
    await click('monitor window approval','#macro-triggers '+role('macro-once'))
    await click('receiver','#macro-pop button[title="'+title+'"]')
    await wait(el('#macro-triggers [data-param=window_id]')+'.value==='+JSON.stringify(title))
    assert.ok(await ui('!!'+el('#macro-triggers .mt-policy[title="rmt-desktop / list_windows"]')))
    await click('trigger-cancel')
    await wait('!document.querySelector("#macro-triggers")')
    assert.ok(!JSON.parse(await readFile(macroFile(home,'library.json'),'utf8')).items.find(i=>i.id==='image').triggers)
    console.log('PASS window picker, nested approval and discarding unsaved monitoring draft')
  } finally {
    if(receiver.exitCode===null){
      const ended=once(receiver,'exit')
      receiver.kill()
      await Promise.race([ended,sleep(1500)])
    }
  }
}
async function policy(mode){
  await click('security')
  const source=await policySource(app.main)
  await click('automation','.security button[data-tab="'+source+'"]')
  const selector='.security '+role('tool-policy')+'[data-tool="find_image"]'
  await setValue(page,selector,mode,'change')
  await wait('!'+el(role('tool-refresh'))+'.disabled && '+el(selector)+'.value==="'+mode+'"')
  await click('security-done')
}
async function polling(){
  const frame=path.join(temp,'frame.png'),template=path.join(temp,'marker.png')
  const [hit,miss]=await ui(`['#ff0000','#0000ff'].map(color=>{
    const c=document.createElement('canvas'),g=c.getContext('2d')
    c.width=c.height=12;g.fillStyle=color;g.fillRect(0,0,12,12)
    return c.toDataURL().split(',')[1]
  })`)
  const display=image=>replaceTestFrame(frame,image)
  await writeFile(template,hit,'base64')
  await display(hit)
  await policy('approve')
  await edit('image')
  await click('trigger-add-poll')
  await setValue(page,role('trigger-tool'),'find_image')
  await setValue(page,role('trigger-interval-ms'),'500')
  await setValue(page,role('trigger-edge'),'rising')
  for(const [field,value] of [['path',frame],['template_path',template]])
    await setValue(page,'#macro-triggers [data-param="'+field+'"]',value)
  await click('tool permissions','#macro-triggers .mt-permissions summary')
  const rule='#macro-triggers .mt-policy[title="rmt-vision / find_image"] small'
  await wait(el(rule)+'?.textContent==="可用"')
  await click('tool permissions','#macro-triggers .mt-permissions summary')
  await shot('poll')
  await save()
  await state('image','ready')
  await sleep(1200)
  for(const n of [1,2]){
    await display(miss)
    await sleep(1400)
    assert.equal(await ui('runs.results.filter(x=>x===442).length'),n-1,'baseline or falling edge fired')
    await display(hit)
    await wait('runs.results.filter(x=>x===442).length==='+n)
    await sleep(1200)
    assert.equal(await ui('runs.results.filter(x=>x===442).length'),n,'steady match fired again')
  }
  await policy('inherit')
  await state('image','error')
  await display(miss)
  await sleep(1100)
  await display(hit)
  await sleep(1100)
  assert.equal(await ui('runs.results.filter(x=>x===442).length'),2,'fired after permission revoked')
  console.log('PASS real image monitoring, baseline, two rising edges, no repeats and permission revocation')
}
async function timer(){
  await edit('timer')
  await click('trigger-add-interval')
  await setValue(page,role('trigger-seconds'),'2')
  await save()
  await state('timer','ready')
  await wait('runs.results.filter(x=>x===238).length>=2')
  await edit('keys')
  const before=await ui('runs.results.filter(x=>x===238).length')
  await wait('runs.results.filter(x=>x===238).length>'+before)
  assert.ok(await ui('!!document.querySelector("#macro-triggers[open]")'))
  await click('trigger-cancel')
  await wait('!document.querySelector("#macro-triggers")')
  await edit('timer')
  const own=await ui('runs.results.filter(x=>x===238).length')
  await sleep(2400)
  assert.equal(await ui('runs.results.filter(x=>x===238).length'),own,'timer ran while editing its own triggers')
  await click('trigger-enabled')
  await save()
  const count=await ui('runs.results.length')
  await sleep(2500)
  assert.equal(await ui('runs.results.length'),count,'disabled timer still running')
  console.log('PASS interval firing across unrelated trigger edits, own trigger protection and disabling')
  if(!process.argv.includes('--daily'))return
  await click('macro-triggers')
  await click('trigger-add-daily')
  const due=new Date(Date.now()+65000)
  due.setSeconds(0,0)
  const time=[due.getHours(),due.getMinutes()].map(n=>String(n).padStart(2,'0')).join(':')
  await setValue(page,role('trigger-time'),time)
  await save()
  await state('timer','ready')
  await page.wait('runs.results.length>'+count,{timeout:75000,label:'daily trigger at '+time})
  assert.ok(Date.now()>=due.getTime(),'daily trigger ran early')
  await sleep(2200)
  assert.deepEqual(await ui('runs.results.slice('+count+')'),[238])
  console.log('PASS one daily run at local time '+time)
}

try {
  await mkdir(path.dirname(library),{recursive:true})
  await mkdir(output,{recursive:true})
  await writeFile(library,JSON.stringify({version:1,items}))
  await prepareSender()
  await start()
  await hotkeys()
  await backgroundInput()
  await polling()
  await timer()
} catch(error) {
  if(app)console.error(await ui(`({runs:window.runs,status:document.querySelector('[data-role=macro-status]')?.textContent,
    rows:[...document.querySelectorAll('[data-macro-id]')].map(el=>[el.dataset.macroId,el.dataset.triggerState,el.title]),
    dialog:document.querySelector('dialog[open]')?.innerText})`).catch(()=>null))
  throw error
} finally {
  if(app)await app.close()
  await rm(temp,{recursive:true,force:true,maxRetries:10,retryDelay:300})
}
