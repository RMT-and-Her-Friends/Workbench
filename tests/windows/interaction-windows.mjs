// Drive only the dialogs owned by this private stdio plugin. No global
// input, clipboard, or selection of real files.
import assert from 'node:assert/strict'
import {spawn} from 'node:child_process'
import {once} from 'node:events'
import {mkdtemp,rm} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {createInterface} from 'node:readline'
import {fileURLToPath} from 'node:url'
import {checkDesktopAvailable} from '../../tools/checks/windows-session.mjs'

if (process.platform !== 'win32') process.exit(0)
checkDesktopAvailable()
const profile = process.argv.includes('--release') ? 'release' : 'debug'
const output = process.env.RMT_WORKBENCH_EXE ? path.dirname(process.env.RMT_WORKBENCH_EXE)
  : fileURLToPath(new URL('../../target/'+profile+'/',import.meta.url))
const exe = process.argv.includes('--unstaged') ? path.join(output,'rmt-interaction.exe')
  : path.join(output,'plugins','rmt-interaction','bin','rmt-interaction.exe')

// Compile once in memory. A closed command set prevents the helper from
// accepting arbitrary handles, messages, scripts or text from the MCP server.
const helper = String.raw`
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
Add-Type @'
using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public static class DialogTest {
  [StructLayout(LayoutKind.Sequential)]
  struct GuiThreadInfo {
    public uint size, flags;
    public IntPtr active, focus, capture, menuOwner, moveSize, caret;
    public int left, top, right, bottom;
  }
  [DllImport("user32")] static extern bool GetGUIThreadInfo(uint thread, ref GuiThreadInfo info);
  [DllImport("user32",CharSet=CharSet.Unicode)] static extern bool PostMessage(IntPtr h,uint msg,IntPtr w,IntPtr l);
  delegate bool Visit(IntPtr h, IntPtr data);
  [DllImport("user32")] static extern bool EnumWindows(Visit visit, IntPtr data);
  [DllImport("user32")] static extern bool EnumChildWindows(IntPtr h, Visit visit, IntPtr data);
  [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32")] static extern IntPtr GetDlgItem(IntPtr h, int id);
  [DllImport("user32")] static extern IntPtr GetParent(IntPtr h);
  [DllImport("user32",CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder name, int size);
  [DllImport("user32",CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder text, int size);
  [DllImport("user32",CharSet=CharSet.Unicode)] static extern IntPtr SendMessageTimeout(IntPtr h,uint msg,IntPtr w,IntPtr l,uint flags,uint timeout,out IntPtr result);
  static readonly uint pid = uint.Parse(Environment.GetEnvironmentVariable("RMT_DIALOG_TEST_PID"));
  static readonly IntPtr zero = IntPtr.Zero;
  static bool Owned(IntPtr h, string cls) {
    uint owner;
    if (h==zero || GetWindowThreadProcessId(h,out owner)==0 || owner!=pid) return false;
    var name = new StringBuilder(128);
    return GetClassName(h,name,name.Capacity)>0 && name.ToString()==cls;
  }
  static IntPtr Find(string kind) {
    string cls = kind=="picker" ? "#32770" : "RmtMacroDialog";
    string title = kind=="notice" ? "若梦兔 · 宏通知" : "若梦兔 · 宏输入";
    if (kind=="picker") title += "　RMT test";
    IntPtr found = zero;
    int count = 0;
    EnumWindows(delegate(IntPtr h, IntPtr unused) {
      if (!Owned(h,cls)) return true;
      var caption = new StringBuilder(128);
      GetWindowText(h,caption,caption.Capacity);
      if (caption.ToString()==title) {found=h; count++;}
      return true;
    },zero);
    if (count>1) throw new Exception("Ambiguous plugin window");
    return found;
  }
  static IntPtr Wait(string kind, bool closed) {
    var clock=Stopwatch.StartNew();
    while (clock.ElapsedMilliseconds<4000) {
      var h=Find(kind);
      if (closed ? h==zero : h!=zero && IsWindowVisible(h)) return h;
      Thread.Sleep(15);
    }
    throw new Exception("Window "+kind+" expected "+(closed?"closed":"visible")+", observed "+(Find(kind)==zero?"absent":"present"));
  }
  static long Send(IntPtr form, IntPtr child, string cls, uint msg, int w, IntPtr l) {
    IntPtr result;
    if (!Owned(form,"RmtMacroDialog") || !Owned(child,cls) || GetParent(child)!=form ||
        SendMessageTimeout(child,msg,new IntPtr(w),l,2,1000,out result)==zero)
      throw new Exception("Rejected target or timed out on "+cls);
    return result.ToInt64();
  }
  static void Key(IntPtr form, IntPtr child, string cls, int key) {
    var clock=Stopwatch.StartNew();
    var info=new GuiThreadInfo { size=(uint)Marshal.SizeOf(typeof(GuiThreadInfo)) };
    while (clock.ElapsedMilliseconds<1500) {
      uint owner;
      uint thread=GetWindowThreadProcessId(form,out owner);
      if (thread==0 || owner!=pid || !Owned(form,"RmtMacroDialog") ||
          !Owned(child,cls) || GetParent(child)!=form)
        throw new Exception("Rejected key target");
      if (GetGUIThreadInfo(thread,ref info) && info.focus==child) {
        if (!PostMessage(child,0x100,new IntPtr(key),new IntPtr(1)))
          throw new Exception("Could not post WM_KEYDOWN");
        return;
      }
      Thread.Sleep(15);
    }
    throw new Exception("Expected focus on "+cls+" before key "+key);
  }
  static string Text(IntPtr form, IntPtr child, string cls) {
    var buffer = Marshal.AllocHGlobal(1024);
    try {
      int len=(int)Send(form,child,cls,13,512,buffer);
      if (len<0 || len>511) throw new Exception("Bad length");
      return Marshal.PtrToStringUni(buffer,len);
    } finally { Marshal.FreeHGlobal(buffer); }
  }
  static void Set(IntPtr form, IntPtr edit, string text) {
    var value=Marshal.StringToHGlobalUni(text);
    try {
      if (Send(form,edit,"Edit",12,0,value)==0 || Text(form,edit,"Edit")!=text)
        throw new Exception("Edit did not accept the value");
    } finally { Marshal.FreeHGlobal(value); }
  }
  static void CheckLabel(IntPtr form, string expected) {
    var clock=Stopwatch.StartNew();
    while (clock.ElapsedMilliseconds<900) {
      bool found=false;
      EnumChildWindows(form,delegate(IntPtr h, IntPtr unused) {
        if (Owned(h,"Static") && Text(form,h,"Static").StartsWith(expected)) found=true;
        return true;
      },zero);
      if (found) return;
      Thread.Sleep(20);
    }
    throw new Exception("Expected label missing");
  }
  public static void Run(string command) {
    string[] parts = command.Split(' ');
    var h=Wait(parts[0],parts[1]=="closed");
    if (parts[1]=="closed" || parts[1]=="visible") return;
    if (parts[0]=="notice") {
      CheckLabel(h,"RMT notification");
      CheckLabel(h,"剩余 ");
      return;
    }
    var field=GetDlgItem(h,3);
    var ok=GetDlgItem(h,1);
    switch (parts[1]) {
      case "text":
        if (Text(h,field,"Edit")!="初始值") throw new Exception("Missing initial value");
        Set(h,field,"若梦兔 🐇"); break;
      case "number":
        Set(h,field,"not-a-number");
        Send(h,ok,"Button",0xf5,0,zero);
        CheckLabel(h,"请输入有效数字");
        Set(h,field,"-12.5"); break;
      case "one":
        if (Send(h,field,"ListBox",0x186,1,zero)!=1) throw new Exception("LB_SETCURSEL");
        break;
      case "many":
        foreach(int i in new int[]{2,0})
          if (Send(h,field,"ListBox",0x185,1,new IntPtr(i))<0) throw new Exception("LB_SETSEL");
        break;
      case "ok": break;
      case "cancel": Send(h,GetDlgItem(h,2),"Button",0xf5,0,zero); return;
      case "enter": Key(h,ok,"Button",13); return;
      case "tab-enter":
        Key(h,ok,"Button",9);
        Key(h,GetDlgItem(h,2),"Button",13); return;
      case "text-enter": Key(h,field,"Edit",13); return;
      case "escape": Key(h,field,"Edit",27); return;
      default: throw new Exception("Unknown test action");
    }
    Send(h,ok,"Button",0xf5,0,zero);
  }
}
'@
[Console]::WriteLine("READY")
while ($null -ne ($cmd = [Console]::ReadLine())) {
  [DialogTest]::Run($cmd)
  [Console]::WriteLine("OK")
}
`

const home = await mkdtemp(path.join(os.tmpdir(),'rmt-dialog-'))
const env = {...process.env,RMT_WORKBENCH_HOME:home,TEMP:home,TMP:home}
const options = {cwd:home,env,windowsHide:true,stdio:['pipe','pipe','inherit'],timeout:50000}
const lines = child=>createInterface({input:child.stdout,crlfDelay:Infinity})[Symbol.asyncIterator]()
const plugin = spawn(exe,[],options)
const closed = once(plugin,'close')
const replies = lines(plugin)
let driver,driverClosed,events,sequence=0
const cancelled = new Set()
function send(method,params,id) {
  plugin.stdin.write(JSON.stringify({jsonrpc:'2.0',id,method,params})+'\n')
  return id
}
async function response(id) {
  for (;;) {
    const line = await replies.next()
    assert.ok(!line.done,'Plugin stopped during request '+id)
    const msg = JSON.parse(line.value)
    if (msg.id===undefined && msg.method?.startsWith('notifications/')) continue
    if (cancelled.has(msg.id) && (msg.error || msg.result?.isError)) continue
    assert.equal(msg.id,id)
    assert.ok(!msg.error,JSON.stringify(msg.error))
    assert.ok(!msg.result.isError,JSON.stringify(msg.result.content))
    return msg.result
  }
}
async function receive(id) {
  let timer
  try {
    return await Promise.race([response(id),new Promise((_,reject)=>{
      timer=setTimeout(()=>reject(new Error('Plugin did not answer request '+id)),6000)
    })])
  } finally {
    clearTimeout(timer)
  }
}
async function drive(command) {
  driver.stdin.write(command+'\n')
  assert.equal((await events.next()).value,'OK',command)
}
const call = (name,args)=>send('tools/call',{name,arguments:args},++sequence)
const ask = args=>call('request_input',{prompt:'RMT test',timeout_ms:10000,...args})
const show = args=>call('show_notification',{text:'RMT notification',countdown:true,...args})
const dismissed = reason=>({accepted:false,reason,value:null})
async function answered(id,kind,expected,earliest=0) {
  const [reply] = await Promise.all([receive(id).then(result=>{
    assert.ok(performance.now()>=earliest,kind+' returned before its deadline')
    return result
  }),drive(kind+' closed')])
  assert.deepEqual(reply.structuredContent,expected)
  assert.deepEqual(JSON.parse(reply.content[0].text),expected)
}
async function stop(requestId,kind) {
  await drive(kind+' visible')
  cancelled.add(requestId)
  send('notifications/cancelled',{requestId,reason:'interaction test'})
  await drive(kind+' closed')
  // An MCP cancellation can legitimately suppress the response.
  await receive(send('tools/list',{},++sequence))
}

try {
  await once(plugin,'spawn')
  const info = await receive(send('initialize',{protocolVersion:'2025-11-25',capabilities:{},
    clientInfo:{name:'interaction-test',version:'1.0.0'}},++sequence))
  assert.equal(info.serverInfo.name,'rmt-interaction')
  send('notifications/initialized')
  driver = spawn(path.join(process.env.SystemRoot,'System32','WindowsPowerShell','v1.0','powershell.exe'),
    ['-NoProfile','-NonInteractive','-EncodedCommand',Buffer.from(helper,'utf16le').toString('base64')],
    {...options,env:{...env,RMT_DIALOG_TEST_PID:String(plugin.pid)}})
  driverClosed=once(driver,'close')
  events=lines(driver)
  assert.equal((await events.next()).value,'READY')
  const optionsList=['甲','乙','丙']
  for (const [mode,action,args,value] of [
    ['文本','text',{initial:'初始值'},'若梦兔 🐇'],
    ['数字','number',{},-12.5],
    ['单选','one',{options:optionsList},'乙'],
    ['多选','many',{options:optionsList},['甲','丙']],
    ['确认','ok',{},true],
    ['确认','cancel',{},null],
    ['确认','enter',{},true],
    ['确认','tab-enter',{},null],
    ['文本','text-enter',{initial:'回车提交'},'回车提交'],
    ['文本','escape',{initial:'取消输入'},null]
  ]) {
    const id = ask({mode,...args})
    await drive('input '+action)
    await answered(id,'input',value===null ? dismissed('cancel') : {accepted:true,reason:'ok',value})
    console.log('PASS request_input',mode,action)
  }
  const waitUntil=performance.now()+1150
  const waiting=show({wait:true,duration_ms:1200})
  await drive('notice countdown')
  await answered(waiting,'notice',{shown:true},waitUntil)
  const background=show({wait:false,duration_ms:1400})
  assert.deepEqual((await receive(background)).structuredContent,{shown:true})
  await drive('notice countdown')
  await drive('notice closed')
  console.log('PASS notification countdown, waiting and non-blocking expiry')
  await stop(ask({mode:'文本'}),'input')
  await stop(show({wait:true,duration_ms:10000}),'notice')
  console.log('PASS MCP cancellation removes pending input and notification windows')
  for (const [mode,kind] of [['文本','input'],['选择文件','picker'],['选择目录','picker']]) {
    const timeout_ms = kind==='input'?1000:2000
    const earliest = performance.now()+timeout_ms-50
    const id=ask({mode,timeout_ms})
    await drive(kind+' visible')
    await answered(id,kind,dismissed('timeout'),earliest)
    console.log('PASS request_input timeout',mode)
  }
  await stop(ask({mode:'选择文件'}),'picker')
  console.log('PASS MCP cancellation removes a pending shell picker')
} finally {
  driver?.stdin.end()
  plugin.stdin.end()
  if (plugin.exitCode===null) plugin.kill()
  await Promise.allSettled([closed,driverClosed])
  await rm(home,{recursive:true,force:true})
}
