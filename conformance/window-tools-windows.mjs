// Exercise the staged desktop MCP service against one disposable WinForms window.
// No input events or clipboard calls. Never choose a target by focus or list order.
import assert from 'node:assert/strict'
import {spawn} from 'node:child_process'
import {randomUUID} from 'node:crypto'
import {once} from 'node:events'
import path from 'node:path'
import {createInterface} from 'node:readline'
import {fileURLToPath} from 'node:url'
import {checkDesktopAvailable} from '../tools/windows-session.mjs'

if (process.platform !== 'win32') process.exit(0)
checkDesktopAvailable()
const profile = process.argv.includes('--release') ? 'release' : 'debug'
const output = process.env.RMT_WORKBENCH_EXE ? path.dirname(process.env.RMT_WORKBENCH_EXE)
  : fileURLToPath(new URL('../target/' + profile + '/',import.meta.url))
const cwd = path.join(output,'plugins','rmt-desktop')
const title = 'RMT Window Test ' + randomUUID()

function openFixture() {
  const script = `
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    Add-Type -AssemblyName System.Windows.Forms
    Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class WindowFixture {
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int command);
  [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
}
'@
    # Match the service's per-monitor physical pixels, including on scaled displays.
    if ([WindowFixture]::SetThreadDpiAwarenessContext([IntPtr](-4)) -eq [IntPtr]::Zero) {
      throw 'Cannot establish per-monitor DPI awareness'
    }
    [Windows.Forms.Application]::EnableVisualStyles()
    $form = New-Object Windows.Forms.Form
    $form.Text = $env:RMT_TEST_WINDOW
    $form.StartPosition = 'CenterScreen'
    $form.AutoScaleMode = 'None'
    $form.MinimumSize = New-Object Drawing.Size(300,200)
    $form.Size = New-Object Drawing.Size(400,240)
    $form.Add_Shown({
      [void][WindowFixture]::ShowWindow($form.Handle,5)
      # Let the initial show and layout complete before accepting move requests.
      [void]$form.BeginInvoke([Action]{
        $form.Update()
        [Console]::WriteLine('READY ' + $PID)
      })
    })
    $timer = New-Object Windows.Forms.Timer
    $timer.Interval = 30000
    $timer.Add_Tick({ $form.Close() })
    $timer.Start()
    [Windows.Forms.Application]::Run($form)
  `
  const exe = path.join(process.env.SystemRoot,'System32','WindowsPowerShell','v1.0','powershell.exe')
  return spawn(exe,['-NoProfile','-NonInteractive','-STA','-EncodedCommand',Buffer.from(script,'utf16le').toString('base64')],
    {windowsHide:true, env:{...process.env,RMT_TEST_WINDOW:title}, stdio:['ignore','pipe','inherit'], timeout:35000})
}

const server = spawn(path.join(cwd,'bin','rmt-desktop.exe'),[],
  {cwd,windowsHide:true,stdio:['pipe','pipe','inherit'],timeout:40000})
await once(server,'spawn')
const closed = once(server,'close')
const lines = createInterface({input:server.stdout,crlfDelay:Infinity})[Symbol.asyncIterator]()
let seq = 0
function send(method,params,id) {
  server.stdin.write(JSON.stringify({jsonrpc:'2.0',id,method,params})+'\n')
}
async function request(method,params) {
  send(method,params,++seq)
  for (;;) {
    const line = await lines.next()
    assert.ok(!line.done,'desktop service closed during '+method)
    const message = JSON.parse(line.value)
    if (message.id === undefined && message.method?.startsWith('notifications/')) continue
    assert.equal(message.id,seq)
    assert.ok(!message.error,JSON.stringify(message.error))
    return message.result
  }
}
async function call(name,args={},invalid=false) {
  const reply = await request('tools/call',{name,arguments:args})
  assert.equal(reply.isError ?? false,invalid,name+' '+(reply.isError ? reply.content[0].text : 'unexpected success'))
  return reply.structuredContent
}

let fixture
async function target() {
  assert.equal(fixture.exitCode,null)
  const {windows,truncated} = await call('list_windows')
  assert.equal(truncated,false,'Cannot safely select a fixture from a truncated window list')
  const matches = windows.filter(w => w.title === title)
  assert.equal(matches.length,1,'Expected a unique test window')
  return {window_id:matches[0].window_id}
}
const act = async (name,args={},invalid=false) => call(name,{...args,...await target()},invalid)

try {
  const info = await request('initialize',{protocolVersion:'2025-11-25',capabilities:{},
    clientInfo:{name:'window-tools-test',version:'1.0.0'}})
  assert.equal(info.serverInfo.name,'rmt-desktop')
  send('notifications/initialized')
  assert.deepEqual(await call('window_exists',{title}),{exists:false})
  fixture = openFixture()
  const ready = createInterface({input:fixture.stdout,crlfDelay:Infinity})[Symbol.asyncIterator]()
  await once(fixture,'spawn')
  const exited = once(fixture,'close')
  assert.equal((await ready.next()).value,'READY '+fixture.pid)
  assert.deepEqual(await call('window_exists',{title}),{exists:true})
  assert.deepEqual(await call('window_exists',{title:title.slice(0,-1)}),{exists:false})
  const row=(await call('list_windows')).windows.find(w=>w.title===title)
  assert.equal(row.process.toLowerCase(),'powershell.exe')
  assert.ok(row.class)
  const criteria={process:'PowerShell.EXE',class:row.class,titleContains:title.slice(4)}
  assert.deepEqual(await call('window_exists',criteria),{exists:true})
  assert.deepEqual(await call('window_exists',{...criteria,class:'wrong-class'}),{exists:false})
  await call('window_exists',{...criteria,title},true)
  await call('window_exists',{},true)

  const initial = await act('get_window_info')
  assert.equal(initial.minimized,false)
  assert.equal(initial.maximized,false)
  assert.equal(initial.topmost,false)
  const x = initial.x+22, y = initial.y+18
  const beforeMove = await target()
  const moved = await call('move_window',{...beforeMove,x,y})
  assert.deepEqual([moved.x,moved.y,moved.width,moved.height],[x,y,initial.width,initial.height])
  const observed = await call('get_window_info',beforeMove)
  assert.deepEqual([observed.x,observed.y],[x,y])
  const stale = await target()
  const width = initial.width+40, height = initial.height+30
  const resized = await call('resize_window',{...stale,width,height})
  assert.deepEqual([resized.x,resized.y,resized.width,resized.height],[x,y,width,height])
  await call('get_window_info',stale,true)
  // A successful SetWindowPos request does not guarantee the application accepted the size.
  await act('resize_window',{width:240,height:160},true)
  const limited = await act('get_window_info')
  assert.ok(limited.width >= 300 && limited.height >= 200)
  assert.equal((await act('set_window_topmost',{topmost:true})).topmost,true)
  assert.equal((await act('set_window_topmost',{topmost:false})).topmost,false)
  assert.equal((await act('maximize_window')).maximized,true)
  await act('move_window',{x,y},true)
  assert.equal((await act('restore_window')).maximized,false)
  assert.equal((await act('minimize_window')).minimized,true)
  assert.deepEqual(await call('window_exists',{title}),{exists:true})
  await act('resize_window',{width,height},true)
  assert.equal((await act('restore_window')).minimized,false)

  const last = await target()
  assert.deepEqual(await call('close_window',last),{requested:true})
  assert.deepEqual(await exited,[0,null])
  assert.deepEqual(await call('window_exists',{title}),{exists:false})
  await call('get_window_info',last,true)
  server.stdin.end()
  assert.deepEqual(await closed,[0,null])
  console.log('Window tools OK (dedicated WinForms window, no clipboard access)')
} finally {
  for (const child of [fixture,server]) {
    if (child && child.exitCode === null && child.signalCode === null) child.kill()
  }
}
