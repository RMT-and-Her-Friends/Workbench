// Run on an unlocked, idle desktop. A click inside the private receiver may
// be needed to activate it. Only the temporary profile permits press_key.
import {macroFile} from './plugin-data.mjs'
import assert from 'node:assert/strict'
import {execFileSync,spawn} from 'node:child_process'
import {randomUUID} from 'node:crypto'
import {once} from 'node:events'
import {mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {createInterface} from 'node:readline'
import {getTargets,launch,root,setValue,sleep,until} from './windows.mjs'

const temp=await mkdtemp(path.join(os.tmpdir(),'rmt-single-key-'))
const home=path.join(temp,'profile'),port=9388
const sender=path.join(temp,'SendQ.exe'),fixture=path.join(temp,'InputReceiver.exe')
// Some browser captions include a zero-width space. The title must remain
// valid for foreground binding even when it needs escaping in the preview.
const title='RMT Single\u200b Key '+randomUUID()
const messages=[]
let app,receiver
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
const role=name=>'[data-role="'+name+'"]'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
async function click(name,selector=role(name)){
  const target=el(selector)
  await wait(target+'?.getClientRects().length && !'+target+'.disabled && !'+target+'.closest("[inert]")')
  await ui(target+'.click();true')
}

async function prepare(){
  const compiler=path.join(process.env.SystemRoot,'Microsoft.NET','Framework64','v4.0.30319','csc.exe')
  const source=path.join(temp,'SendQ.cs')
  await writeFile(source,`
using System;
using System.Drawing;
using System.Runtime.InteropServices;
using System.Windows.Forms;
class SendQ {
  [StructLayout(LayoutKind.Explicit,Size=40)]
  struct Input {
    [FieldOffset(0)] public uint type;
    [FieldOffset(8)] public ushort key;
    [FieldOffset(12)] public uint flags;
    [FieldOffset(20)] public uint mouseFlags;
  }
  [DllImport("user32.dll",SetLastError=true)] static extern bool RegisterHotKey(IntPtr hwnd,int id,uint mods,uint key);
  [DllImport("user32.dll")] static extern bool UnregisterHotKey(IntPtr hwnd,int id);
  [DllImport("user32.dll")] static extern short GetAsyncKeyState(int key);
  [DllImport("user32.dll")] static extern uint SendInput(uint count,Input[] input,int size);
  [DllImport("user32.dll",CharSet=CharSet.Unicode)] static extern IntPtr FindWindow(string cls,string name);
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr hwnd,ref Point point);
  [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(Point point);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd,out uint pid);
  static int Main(string[] args) {
    const ushort q=0x51;
    var hwnd=FindWindow(null,args[0]);
    uint pid;
    if(hwnd==IntPtr.Zero || GetWindowThreadProcessId(hwnd,out pid)==0 || pid!=uint.Parse(args[1])) return 4;
    if(args[2]=="focus"){
      if(hwnd==GetForegroundWindow()) return 0;
      var point=new Point(110,80);
      if(!ClientToScreen(hwnd,ref point) || WindowFromPoint(point)!=hwnd) return 4;
      var old=Cursor.Position;
      var click=new Input[]{new Input{mouseFlags=2},new Input{mouseFlags=4}};
      try {
        Cursor.Position=point;
        if(Control.MouseButtons!=MouseButtons.None || Control.ModifierKeys!=Keys.None ||
           Cursor.Position!=point || WindowFromPoint(Cursor.Position)!=hwnd) return 4;
        uint sent=SendInput(2,click,40);
        if(sent==1) SendInput(1,new Input[]{click[1]},40);
        return sent==2 ? 0 : 5;
      } finally { if(Cursor.Position==point) Cursor.Position=old; }
    }
    if(RegisterHotKey(IntPtr.Zero,1,0,q)){
      UnregisterHotKey(IntPtr.Zero,1);
      return args[2]=="released" ? 0 : 1;
    }
    if(args[2]!="send") return 1;
    if(Marshal.GetLastWin32Error()!=1409) return 2;
    foreach(int k in new int[]{16,17,18,91,92,q,65}) if(GetAsyncKeyState(k)<0) return 3;
    var batch=new Input[]{new Input{type=1,key=q},new Input{type=1,key=q,flags=2}};
    if(hwnd!=GetForegroundWindow()) return 4;
    uint n=SendInput(2,batch,40);
    if(n==1) SendInput(1,new Input[]{batch[1]},40);
    return n==2 ? 0 : 5;
  }
}`)
  const compile=(...args)=>execFileSync(compiler,['/nologo','/platform:x64',...args],{windowsHide:true,timeout:15000})
  compile('/out:'+sender,source)
  compile('/target:winexe','/out:'+fixture,path.join(root,'conformance','InputReceiver.cs'),path.join(root,'conformance','SandboxFocus.cs'))
}

async function edit(){
  await click('macro-new')
  await click('macro-add')
  await click('press_key','[data-macro-tool=press_key]')
  const param=name=>'[data-action=press_key] [data-param='+name+']'
  await setValue(app.main,param('key'),'A')
  for(const [field,value] of Object.entries({count:3,hold_ms:20,interval_ms:100})){
    await setValue(app.main,param(field),String(value))
  }
  const target=el(param('window_id')),warning=el('[data-action=press_key] .mc-warning')
  for(const mode of ['foreground','background','foreground']){
    assert.equal(await setValue(app.main,param('mode'),mode),mode)
    const required=mode==='background'
    assert.equal(await ui(target+'.value'),'')
    assert.equal(await ui(target+'.getAttribute("aria-required")'),String(required))
    assert.equal(await ui(target+'.closest(".mf-field").querySelector(".mf-required").getClientRects().length>0'),required)
    assert.equal(await ui(target+'.validity.valid'),!required)
    const error=await ui(warning+'.textContent')
    if(required)assert.match(error,/目标窗口/)
    else assert.equal(error,'')
  }
  console.log('PASS blank window valid in foreground, required in background, valid again in foreground')
  await click('macro-triggers')
  await click('trigger-add-hotkey')
  for(const mod of ['ctrl','alt','shift']){
    const name='trigger-'+mod
    if(await ui(el(role(name))+'.checked'))await click(name)
  }
  await setValue(app.main,role('trigger-key'),'Q')
  await click('permissions','#macro-triggers .mt-permissions summary')
  const rule='#macro-triggers '+role('trigger-policy')
  assert.deepEqual(await ui('[...document.querySelectorAll('+JSON.stringify(rule)+')].map(s=>s.dataset.tool)'),['press_key'])
  await setValue(app.main,rule,'approve','change')
  await wait('!'+el(role('tool-refresh'))+'.disabled && '+el(rule)+'.value==="approve"')
}

try {
  await prepare()
  assert.equal((await getTargets(port)).length,0)
  app=await launch({home,port})
  await wait('!!document.querySelector("[data-macro-tool=press_key]")')
  await edit()
  receiver=spawn(fixture,[title,'--foreground-only'],{stdio:['ignore','pipe','inherit']})
  let activeAt=0
  createInterface({input:receiver.stdout}).on('line',line=>{
    if(line==='ACTIVE')activeAt=Date.now()
    else messages.push(line)
  })
  console.log('Waiting for foreground test receiver: '+title)
  const probe=action=>execFileSync(sender,[title,String(receiver.pid),action],{windowsHide:true,timeout:5000})
  await until('test receiver ready',()=>messages.includes('READY True'))
  await sleep(400)
  if(Date.now()-activeAt>=200)probe('focus')
  await until('foreground test receiver',()=>Date.now()-activeAt<200,5000)
  await click('trigger-save')
  await wait('!document.querySelector("#macro-triggers[open]")')
  const [macro]=JSON.parse(await readFile(macroFile(home,'library.json'),'utf8')).items
  assert.equal(macro.triggers[0].key,'Q')
  assert.equal(macro.triggers[0].enabled,true)
  assert.equal(macro.steps[0].args.key,'A')
  assert.equal(macro.steps[0].args.count,3)
  assert.equal(macro.steps[0].args.hold_ms,20)
  assert.equal(macro.steps[0].args.interval_ms,100)
  assert.equal(macro.steps[0].args.mode,'foreground')
  assert.ok(!Object.hasOwn(macro.steps[0].args,'window_id'))
  await wait(el('[data-macro-id="'+macro.id+'"]')+'?.dataset.triggerState==="ready"')
  assert.equal(app.child.exitCode,null)
  assert.equal(receiver.exitCode,null)
  assert.ok(Date.now()-activeAt<250,'receiver lost focus before Q')
  assert.ok(!messages.includes('KEY A'))
  probe('send')
  await wait(el(role('macro-status'))+'.dataset.state==="success"')
  const presses=()=>messages.filter(line=>line==='KEY A').length
  await until('three A presses received by foreground fixture',()=>presses()>=3)
  assert.equal(presses(),3)
  console.log('PASS registered Q triggered three A presses with a zero-width space in the foreground title')
  await click('macro-pause')
  await wait(el('[data-macro-id="'+macro.id+'"]')+'?.dataset.triggerState==="paused"')
  probe('released')
  console.log('PASS pausing triggers gave Q back to Windows')
} finally {
  try {if(app)await app.close()}
  finally {
    if(receiver?.exitCode===null){
      const ended=once(receiver,'exit')
      receiver.kill()
      await Promise.race([ended,sleep(1500)])
    }
    await rm(temp,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
