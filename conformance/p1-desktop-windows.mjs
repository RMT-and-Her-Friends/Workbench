// A private WPF form and a separate GDI surface. No keyboard, mouse, desktop
// capture or system clipboard operations. Run after staging the Windows plugins.
import assert from 'node:assert/strict'
import {spawn} from 'node:child_process'
import {randomUUID} from 'node:crypto'
import {once} from 'node:events'
import {mkdtemp,readFile,realpath,rm} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {createInterface} from 'node:readline'
import {fileURLToPath} from 'node:url'
import {checkDesktopAvailable} from '../tools/windows-session.mjs'

if (process.platform !== 'win32') process.exit(0)
checkDesktopAvailable()
const profile = process.argv.includes('--release') ? 'release' : 'debug'
const output = process.env.RMT_WORKBENCH_EXE ? path.dirname(process.env.RMT_WORKBENCH_EXE)
  : fileURLToPath(new URL('../target/'+profile+'/',import.meta.url))
const title = 'RMT Export '+randomUUID()
const secret = randomUUID()
const script = `
  $ErrorActionPreference = 'Stop'
  $ProgressPreference = 'SilentlyContinue'
  Add-Type -AssemblyName PresentationFramework,System.Windows.Forms
  [xml]$xaml = @'
<Window xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
        ShowActivated="False" Width="320" Height="230">
  <StackPanel Margin="8">
    <TextBox AutomationProperties.AutomationId="message" AutomationProperties.Name="Message"/>
    <PasswordBox AutomationProperties.AutomationId="secret" Name="secret"/>
    <CheckBox AutomationProperties.AutomationId="ready" Content="Ready" IsChecked="True"/>
    <ListBox SelectionMode="Multiple">
      <ListBoxItem AutomationProperties.AutomationId="option" Content="Alpha"/>
    </ListBox>
    <Button Content="Duplicate"/>
    <Button Content="Duplicate"/>
  </StackPanel>
</Window>
'@
  $window = [Windows.Markup.XamlReader]::Load([Xml.XmlNodeReader]::new($xaml))
  $window.Title = $env:RMT_P1_TITLE
  $window.FindName('secret').Password = $env:RMT_P1_SECRET
  $surface = [Windows.Forms.Form]::new()
  $surface.Text = $env:RMT_P1_TITLE + ' GDI'
  $surface.BackColor = [Drawing.Color]::SeaGreen
  $surface.ClientSize = [Drawing.Size]::new(180,100)
  # Initialize the WinForms surface after WPF has taken the launcher's
  # first-show flags. Both windows must be visible before enumeration.
  $window.Add_ContentRendered({
    $surface.Show()
    $surface.Update()
    [Console]::WriteLine('READY '+$PID)
  })
  [void][Windows.Application]::new().Run($window)
`
const root = await mkdtemp(path.join(await realpath(os.tmpdir()),'rmt-export-'))
const fixture = spawn(path.join(process.env.SystemRoot,'System32','WindowsPowerShell','v1.0','powershell.exe'),
  ['-NoProfile','-NonInteractive','-STA','-EncodedCommand',Buffer.from(script,'utf16le').toString('base64')],
  {windowsHide:true,timeout:60000,stdio:['ignore','pipe','inherit'],
    env:{...process.env,RMT_P1_TITLE:title,RMT_P1_SECRET:secret}})
const exited = once(fixture,'close')

async function withPlugin(pack,windowTitle,test) {
  const cwd = path.join(output,'plugins','rmt-'+pack)
  const child = spawn(path.join(cwd,'bin','rmt-'+pack+'.exe'),[],
    {cwd,windowsHide:true,timeout:25000,stdio:['pipe','pipe','inherit']})
  const closed = once(child,'close')
  const lines = createInterface({input:child.stdout,crlfDelay:Infinity})[Symbol.asyncIterator]()
  let seq = 0
  const send = (method,params,id) => child.stdin.write(JSON.stringify({jsonrpc:'2.0',method,params,id})+'\n')
  async function request(method,params) {
    send(method,params,++seq)
    for (;;) {
      const line = await lines.next()
      assert.ok(!line.done,pack+' exited during '+method)
      assert.ok(!line.value.includes(secret),'password in tool response')
      const msg = JSON.parse(line.value)
      if (msg.id === undefined && msg.method?.startsWith('notifications/')) continue
      assert.equal(msg.id,seq)
      assert.ok(!msg.error,JSON.stringify(msg.error))
      return msg.result
    }
  }
  async function call(name,args={},invalid=false) {
    const reply = await request('tools/call',{name,arguments:args})
    assert.equal(reply.isError ?? false,invalid,name+' '+(reply.isError ? reply.content[0].text : 'unexpected success'))
    assert.ok(!reply.content.some(item=>item.type==='image'))
    return reply.structuredContent
  }
  try {
    const info = await request('initialize',{protocolVersion:'2025-11-25',capabilities:{},
      clientInfo:{name:'p1-desktop-test',version:'1.0.0'}})
    assert.equal(info.serverInfo.name,'rmt-'+pack)
    send('notifications/initialized')
    const {windows,truncated} = await call('list_windows')
    assert.equal(truncated,false)
    const matches = windows.filter(w=>w.title===windowTitle)
    assert.equal(matches.length,1,'Expected one private test surface')
    await test((name,args,invalid)=>{
      assert.equal(fixture.exitCode,null)
      return call(name,{...args,window_id:matches[0].window_id},invalid)
    })
  } finally {
    child.stdin.end()
    await closed
  }
}

try {
  const lines = createInterface({input:fixture.stdout})[Symbol.asyncIterator]()
  assert.equal((await lines.next()).value,'READY '+fixture.pid)
  await withPlugin('uia',title,async call=>{
    const read = automation_id=>call('read_control',{automation_id})
    const set = (automation_id,action)=>call('set_control_state',{automation_id,action})
    const text = '若梦兔 42'
    await call('set_control_value',{automation_id:'message',value:text})
    const field = await read('message')
    assert.equal(field.source,'value')
    assert.equal(field.text,text)
    await call('read_control',{automation_id:'secret'},true)
    await call('read_control',{name:'Duplicate',control_type:'Button'},true)
    await call('set_control_state',{automation_id:'secret',action:'check'},true)
    assert.equal((await read('ready')).checked,true)
    assert.equal((await set('ready','check')).updated,false)
    assert.equal((await set('ready','uncheck')).checked,false)
    assert.equal((await set('ready','toggle')).checked,true)
    assert.equal((await read('ready')).checked,true)
    assert.equal((await set('option','select')).selected,true)
    assert.equal((await read('option')).selected,true)
    assert.equal((await set('option','deselect')).selected,false)
    assert.equal((await read('option')).selected,false)
    console.log('PASS UIA text, private fields, ambiguous selectors, toggle and selection')
  })
  await withPlugin('desktop',title+' GDI',async call=>{
    const output_path = path.join(root,'局部截图.png')
    const region = {x:3,y:2,width:24,height:18}
    const args = {destination:'file',region,output_path}
    const result = await call('export_screenshot',args)
    assert.deepEqual(result,{...region,destination:'file',path:output_path})
    const image = await readFile(output_path)
    assert.equal(image.subarray(0,8).toString('hex'),'89504e470d0a1a0a')
    assert.equal(image.readUInt32BE(16),region.width)
    assert.equal(image.readUInt32BE(20),region.height)
    await call('export_screenshot',args,true)
    assert.deepEqual(await readFile(output_path),image)
    console.log('PASS cropped local PNG, no MCP image and no replacement')
  })
} finally {
  if (fixture.exitCode === null) fixture.kill()
  await exited
  await rm(root,{recursive:true,force:true})
}
