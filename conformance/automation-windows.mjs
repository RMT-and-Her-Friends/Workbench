// Exercise the real WebView, native tools and a disposable test window.
// The loopback provider only requests the enumerated random fixture. No model
// service, external site or user application receives any input.
import assert from 'node:assert/strict'
import {spawn,execFileSync} from 'node:child_process'
import {randomUUID} from 'node:crypto'
import {once} from 'node:events'
import {mkdir,mkdtemp,readFile,readdir,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:http'
import os from 'node:os'
import path from 'node:path'
import {assertBackgroundServices,getTargets,launch,root,setValue,sleep,until} from './windows.mjs'

const temp = await mkdtemp(path.join(os.tmpdir(),'rmt-actions-'))
const home = path.join(temp,'profile')
const cwd = path.join(temp,'工作记录')
const file = path.join(cwd,'发布清单.md')
const picture = path.join(cwd,'验收.png')
const title = 'RMT Test ' + randomUUID().slice(0,12)
const inputOnly = process.argv.includes('--input-only')
const output = path.join(root,'dist','screenshots')
const command = "Write-Output ('6 x 7 = ' + (6 * 7))"
const slow = 'Start-Sleep -Seconds 15'
const text = '# 发布清单\r\n- 实机验证　待完成\r\n- 整理截图\r\n'
const question = '要把哪一项标为完成？'
const options = ['实机验证','整理截图']
const plan = ['确认修改内容','创建清单并更新进度','搜索核对结果']
const call = (name,args={}) => ({id:'rmt_'+randomUUID(),type:'function',
  function:{name,arguments:JSON.stringify(args)}})
const update = done => call('update_plan',{steps:plan.map((text,i)=>({text,
  status:done?'completed':i===0?'in_progress':'pending'}))})

let app, fixture, observed = '', failure, target, screenshot
function receiver() {
  const script = `
    $ErrorActionPreference = 'Stop'
    Add-Type -AssemblyName System.Windows.Forms
    Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class FixtureWindow {
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int command);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window, out uint pid);
  public static bool Active(IntPtr receiver,uint workbench) {
    uint pid;
    var window = GetForegroundWindow();
    GetWindowThreadProcessId(window, out pid);
    return window == receiver || pid == workbench;
  }
}
'@
    [System.Windows.Forms.Application]::EnableVisualStyles()
    $form = New-Object Windows.Forms.Form
    $form.Text = $env:RMT_TEST_WINDOW
    $form.StartPosition = 'CenterScreen'
    $form.ClientSize = New-Object Drawing.Size(480,210)
    $form.AutoScaleMode = 'None'
    $form.BackColor = [Drawing.Color]::FromArgb(25,49,52)
    $form.KeyPreview = $true
    $form.FormBorderStyle = 'FixedSingle'
    $label = New-Object Windows.Forms.Label
    $label.Text = '等待输入'
    $label.Font = New-Object Drawing.Font('Microsoft YaHei UI',20)
    $label.ForeColor = [Drawing.Color]::FromArgb(145,229,200)
    $label.TextAlign = 'MiddleCenter'
    $label.Dock = 'Fill'
    $form.Controls.Add($label)
    $label.Add_Paint({
      $g=$_.Graphics
      $g.FillRectangle([Drawing.Brushes]::OrangeRed,30,26,32,26)
      $g.FillRectangle([Drawing.Brushes]::Gold,42,33,12,12)
    })
    $label.Add_MouseMove({
      [Console]::WriteLine('MOVE ' + $_.X + ' ' + $_.Y)
      if ($_.Button -eq 'Left') { [Console]::WriteLine('DRAG') }
    })
    $label.Add_MouseUp({ [Console]::WriteLine('UP ' + $_.Button + ' ' + $_.X + ' ' + $_.Y) })
    $form.Add_MouseWheel({ [Console]::WriteLine('WHEEL ' + $_.Delta) })
    $label.Add_MouseDown({
      if ($_.Button -eq 'Left') {
        [Console]::WriteLine('CLICK')
        $label.Text = '单击已接收'
      }
    })
    $form.Add_KeyDown({
      if ($_.KeyCode -eq 'A') {
        [Console]::WriteLine('KEY A')
        if ($label.Text -eq '单击已接收') { $label.Text = "若梦兔" + [Environment]::NewLine + "RMT 8372" }
      }
      if ($_.Control -and $_.KeyCode -eq 'B') { [Console]::WriteLine('CTRL B') }
      if ($_.KeyCode -eq 'J') { [Console]::WriteLine('DOWN J') }
      if ($_.KeyCode -eq 'K') { [Console]::WriteLine('DOWN K') }
    })
    $form.Add_KeyUp({ if ($_.KeyCode -eq 'J') { [Console]::WriteLine('UP J') } })
    $form.Add_KeyPress({ [Console]::WriteLine('CHAR ' + [int]$_.KeyChar) })
    $form.Add_Shown({
      [void][FixtureWindow]::ShowWindow($form.Handle,5)
      $form.Activate()
      [Console]::WriteLine('READY ' + [FixtureWindow]::IsWindowVisible($form.Handle) + ' ' + ([FixtureWindow]::GetForegroundWindow() -eq $form.Handle))
    })
    $focus = New-Object Windows.Forms.Timer
    $focus.Interval = 100
    $focus.Add_Tick({ if ([FixtureWindow]::Active($form.Handle, [uint32]$env:RMT_TEST_WORKBENCH)) { [Console]::WriteLine('ACTIVE') } })
    $focus.Start()
    $timer = New-Object Windows.Forms.Timer
    $timer.Interval = 150000
    $timer.Add_Tick({ $form.Close() })
    $timer.Start()
    [Windows.Forms.Application]::Run($form)
  `
  const exe = path.join(process.env.SystemRoot,'System32','WindowsPowerShell','v1.0','powershell.exe')
  fixture = spawn(exe,['-NoProfile','-NonInteractive','-STA','-EncodedCommand',Buffer.from(script,'utf16le').toString('base64')],
    {env:{...process.env,RMT_TEST_WINDOW:title,RMT_TEST_WORKBENCH:String(app.child.pid)},windowsHide:true,stdio:['ignore','pipe','pipe']})
  observeReceiver()
}

function inputReceiver() {
  const exe=path.join(temp,'RmtInputReceiver.exe')
  const compiler=path.join(process.env.SystemRoot,'Microsoft.NET','Framework64','v4.0.30319','csc.exe')
  execFileSync(compiler,['/nologo','/target:winexe','/out:'+exe,path.join(root,'conformance','InputReceiver.cs')],
    {windowsHide:true,timeout:15000})
  fixture=spawn(exe,[title],{stdio:['ignore','pipe','pipe']})
  observeReceiver()
}

function observeReceiver() {
  fixture.stdout.on('data',data=>{
    if (/^ACTIVE\r?$/m.test(data.toString())) fixture.activeAt = Date.now()
    observed += data.toString().replaceAll(/^ACTIVE\r?\n/gm,'')
  })
  fixture.stderr.on('data',data=>{ console.error('Fixture',String(data)) })
  fixture.on('error',error=>{failure=error})
  fixture.on('exit',()=>{ if (!observed.includes('KEY A')) failure ??= new Error('Test window exited early') })
}
const program = []
const round = (verify,reply) => program.push({verify,reply})
function initial(messages,tools) {
  assert.equal(messages.at(-1).role,'user')
  assert.equal(typeof messages.at(-1).content,'string')
  assert.ok(messages.every(m=>!m.tool_calls && m.role!=='tool' && typeof m.content==='string'))
  const names = tools.map(t=>t.function.name)
  for (const name of ['update_plan','ask_user','write_file','edit_file','search_files','run_command','view_image',
    'list_windows','focus_window','capture_window','click_window','press_key','move_mouse','key_chord','type_text',
    'scroll_mouse','drag_mouse','input_sequence','screen_mouse','find_image','find_images','find_color_pattern',
    'list_ocr_languages','read_text','find_text','list_controls','find_control','invoke_control','set_control_value']) assert.ok(names.includes(name),name)
  assert.equal(names.length,36)
  assert.equal(new Set(names).size,names.length)
}
function results(messages,names,hasImage=false) {
  let end = messages.length
  if (hasImage) {
    const msg = messages[--end]
    assert.equal(msg.role,'user')
    assert.deepEqual(msg.content.map(c=>c.type),['text','image_url'])
    const image = msg.content[1].image_url.url
    assert.match(image,/^data:image\/png;base64,iVBOR/)
    screenshot = Buffer.from(image.split(',')[1],'base64')
    assert.ok(screenshot.byteLength > 100)
  }
  const assistant = messages[end-names.length-1]
  assert.equal(assistant.role,'assistant')
  assert.deepEqual(assistant.tool_calls.map(c=>c.function.name),names)
  return messages.slice(end-names.length,end).map((m,i)=>{
    assert.equal(m.role,'tool')
    assert.equal(m.tool_call_id,assistant.tool_calls[i].id)
    assert.ok(!m.content.includes('base64,'))
    const data = JSON.parse(m.content)
    if (!data.ok) throw new Error(names[i] + ' ' + data.code + ' ' + data.error)
    return data.result
  })
}
const server = createServer(async(req,res)=>{
  try {
    assert.equal(req.url,'/v1/chat/completions')
    assert.equal(req.method,'POST')
    const chunks=[]
    for await (const chunk of req) chunks.push(chunk)
    const {messages,tools} = JSON.parse(Buffer.concat(chunks))
    const next = program.shift()
    assert.ok(next,'unexpected provider request')
    await next.verify(messages,tools)
    const value = typeof next.reply === 'function' ? next.reply() : next.reply
    const calls = Array.isArray(value)
    const message = {role:'assistant',...(calls?{content:null,tool_calls:value}:{content:value})}
    res.writeHead(200,{'Content-Type':'application/json'})
    res.end(JSON.stringify({choices:[{index:0,message,finish_reason:calls?'tool_calls':'stop'}]}))
  } catch (error) {
    failure ??= error
    res.writeHead(400)
    res.end()
  }
})
const selector = id=>'[data-role="'+id+'"]'
const btn = id=>`[...document.querySelectorAll('${selector(id)}')].find(n=>n.getClientRects().length&&!n.disabled)`
const ui = expression=>app.main.eval(expression)
async function wait(label,expression) {
  await until(label,()=>failure || (typeof expression==='function'?expression():ui(expression)))
  if (failure) throw failure
}
async function click(id) {
  await wait(id,`!!${btn(id)}`)
  await ui(`${btn(id)}.click(); true`)
}
const fill = (id,value)=>setValue(app.main,selector(id),value)
async function submit(prompt) {
  await fill('composer',prompt)
  await click('send')
}
async function complete(text) {
  await wait(text,`!${btn('stop')} && document.querySelector('.messages').lastElementChild.textContent.includes(${JSON.stringify(text)})`)
  assert.equal(program.length,0)
}
async function confirm(name,expected,id='allow-once',before) {
  await wait(name,`!!${btn(id)} && document.querySelector('.permission')?.textContent.includes(${JSON.stringify(expected)})`)
  assert.equal(await ui(`!!${btn('allow-chat')}`),name !== 'question')
  if (before) await before()
  await click(id)
  await wait(name+' resolved',`!document.querySelector('.permission') || !document.querySelector('.permission').textContent.includes(${JSON.stringify(expected)})`)
}
async function shot(name) {
  await sleep(200)
  const {result} = await app.main.send('Page.captureScreenshot',{format:'png'})
  await writeFile(path.join(output,'ai-'+name+'.png'),Buffer.from(result.data,'base64'))
}

try {
  await mkdir(cwd)
  await mkdir(output,{recursive:true})
  server.listen(0,'127.0.0.1')
  await once(server,'listening')
  const port=9376
  if(inputOnly) {
    await mkdir(home)
    await writeFile(path.join(home,'rmt-input.json'),JSON.stringify({mode:'background',foreground_backend:'windows_event'}))
  }
  assert.equal((await getTargets(port)).length,0)
  app = await launch({home,port})
  await click('settings')
  await wait('provider',`!!${btn('base')}`)
  await fill('base','http://127.0.0.1:'+server.address().port+'/v1')
  await fill('model','local-tools')
  await click('save-settings')
  await wait('settings closed',`!${btn('save-settings')}`)
  await click('tool-toggle')
  await click('tool-manage')
  await wait('tool picker',`document.querySelectorAll('#tool-menu:popover-open input:checked').length===36`)
  if (!inputOnly) await shot('toolbox')
  assert.equal(await ui("document.querySelectorAll('[data-role=tool-server][data-online=true]').length"),9)
  await ui("document.querySelector('[data-role=tool-servers]').open=true; true")
  await click('tool-refresh')
  await wait('MCP tools refreshed',`!!${btn('tool-refresh')} && document.querySelectorAll('[data-role=tool-server][data-online=true]').length===9`)
  if (!inputOnly) await shot('mcp')
  assertBackgroundServices(app)
  await ui("document.querySelector('#tool-menu').hidePopover(); true")

  if (!inputOnly && !process.argv.includes('--desktop-only')) {
    round(initial,[update(false),call('ask_user',{question,options})])
    round(messages=>{
      const [steps,answer]=results(messages,['update_plan','ask_user'])
      assert.equal(steps.steps.length,3)
      assert.equal(answer.choice,options[0])
    },[call('write_file',{path:file,content:text}),call('edit_file',{path:file,old_text:'待完成',new_text:'已完成'}),
      call('search_files',{path:cwd,query:'已完成'})])
    round(async messages=>{
      const [created,edited,searched]=results(messages,['write_file','edit_file','search_files'])
      assert.ok(created.created)
      assert.equal(edited.replacements,1)
      assert.equal(searched.matches[0].line,2)
      assert.equal(searched.matches[0].path,file)
      assert.equal(await readFile(file,'utf8'),text.replace('待完成','已完成'))
    },[update(true)])
    round(messages=>results(messages,['update_plan']),'已创建 **发布清单.md**，并核对了第 2 行的实机验证状态。')
    await submit('帮我整理一份发布清单，确认要更新的事项，再写入文件并核对。')
    await confirm('question',question,'choice-0',async()=>{
      assert.equal(await ui(`!!${btn('allow-once')}`),false)
      assert.equal(await ui("document.querySelectorAll('.plan-item').length"),3)
      await shot('question')
    })
    await confirm('write',text.slice(0,6),'allow-once',async()=>{
      assert.deepEqual(await readdir(cwd),[])
      assert.equal(await ui("document.querySelector('.permission .path').textContent"),file)
    })
    await confirm('edit','修改后','allow-once',async()=>{
      assert.equal(await readFile(file,'utf8'),text)
      await shot('edit')
    })
    await confirm('search','已完成')
    await complete('实机验证状态')
    await shot('actions')
    console.log('PASS plan, user choice, approved creation and precise replacement, recursive search')

    const forbidden = path.join(cwd,'不应创建.txt')
    round(initial,[call('write_file',{path:forbidden,content:'no'})])
    round(messages=>assert.equal(JSON.parse(messages.at(-1).content).code,'denied'),'已跳过新建文件。')
    await submit('试一下拒绝写入。')
    await confirm('denial',forbidden,'deny-tool')
    await complete('已跳过')
    assert.deepEqual(await readdir(cwd),[path.basename(file)])
    round(initial,[call('run_command',{cwd,command})])
    round(messages=>{
      const [run]=results(messages,['run_command'])
      assert.equal(run.exit_code,0)
      assert.equal(run.stdout.trim(),'6 x 7 = 42')
    },'命令执行成功，结果为 **42**。')
    await submit('用 PowerShell 计算 6 × 7。')
    await confirm('command',command,'allow-once',async()=>{
      assert.equal(await ui("document.querySelector('.permission .tool-preview').textContent"),command)
      await shot('terminal')
    })
    await complete('命令执行成功')
    round(initial,[call('run_command',{cwd,command:slow})])
    await submit('测试中途停止等待。')
    await confirm('cancel',slow)
    await wait('command started',`!!document.querySelector('.messages article:last-child [data-state=running]')`)
    await sleep(430)
    await click('stop')
    await wait('cancelled',`!!document.querySelector('.messages article:last-child [data-state=stopped]')`)
    console.log('PASS denied write, shell output and cancellation')
  }
  if (inputOnly) inputReceiver()
  else receiver()
  await wait('fixture ready',()=>/^READY (True|False)/m.test(observed))
  assert.ok(observed.includes('READY True'), observed)
  await sleep(300)
  if(inputOnly) await testInputRoutes()
  else await testDesktop()
  assert.equal((await app.close()).code,0)
  app=undefined
  const dir=path.join(home,'ai','chats')
  const chats=await readdir(dir)
  assert.equal(chats.length,1)
  const saved=await readFile(path.join(dir,chats[0]),'utf8')
  for (const privateData of ['data:image','"ticket"',command,slow,'6 x 7 = 42',question,'- 实机验证','RMT 8372','冬雪42','marker.png']) {
    assert.ok(!saved.includes(privateData),'transient receipt in history')
  }
  console.log('PASS compact history')
} catch (error) {
  if (observed) console.error('Receiver:',observed.slice(-620))
  if (app) console.error(await ui("[...document.querySelectorAll('.messages article:last-child .tool-step')].map(n=>[n.dataset.state,n.querySelector('.step-name')?.textContent,n.dataset.state==='error' && n.querySelector('.step-info > div:last-child')?.textContent?.slice(0,80)])").catch(()=>[]))
  throw failure ?? error
} finally {
  server.close()
  server.closeAllConnections()
  if (fixture && fixture.exitCode===null) fixture.kill()
  try { await app?.close(false) } finally {
    assert.equal(path.dirname(temp),path.resolve(os.tmpdir()))
    assert.ok(path.basename(temp).startsWith('rmt-actions-'))
    await rm(temp,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}

async function testDesktop() {
  round(initial,[call('list_windows')])
  round(messages=>{
    const [list]=results(messages,['list_windows'])
    const candidates=list.windows.filter(w=>w.title===title)
    assert.equal(candidates.length,1,'private fixture missing')
    target = candidates[0]
    assert.ok(target.width>=300 && target.height>=140)
    assert.ok(target.window_id)
  },()=>[
    call('get_pixel_color',{window_id:target.window_id,x:5,y:5}),
    call('find_color',{window_id:target.window_id,color:'#193134',tolerance:0}),
    call('wait',{milliseconds:150}),
  ])
  round(messages=>{
    const [pixel,match,delay]=results(messages,['get_pixel_color','find_color','wait'])
    assert.equal(pixel.color.toUpperCase(),'#193134')
    assert.equal(match.found,true)
    assert.equal(delay.milliseconds,150)
    assert.ok(!JSON.stringify(messages).includes('data:image'))
    console.log('PASS local pixel color and search with no image upload, short wait')
  },()=>[
    call('focus_window',{window_id:target.window_id}),
    call('click_window',{window_id:target.window_id,x:80,y:80}),
    call('press_key',{window_id:target.window_id,key:'A'}),
  ])
  round(messages=>{
    const [focus,click,key]=results(messages,['focus_window','click_window','press_key'])
    assert.ok(focus.focused && click.clicked && key.pressed)
  },()=>[call('capture_window',{window_id:target.window_id})])
  round(messages=>{
    const [shot]=results(messages,['capture_window'],true)
    assert.equal(shot.width,target.width)
    assert.equal(shot.height,target.height)
    assert.equal(shot.window_id,target.window_id)
    assert.equal(shot.image,undefined)
  },'测试窗口已收到一次左键单击和一次 **A** 键输入，截图已返回。')
  await submit('在测试窗口取色并查找相同颜色，等待 150 毫秒，然后单击并按 A 键，截图核对结果。')
  await confirm('window list','可见窗口列表')
  for (const name of ['get_pixel_color','find_color']) {
    await wait(name, `!!${btn('allow-once')} && document.querySelector('.permission .path')?.textContent.includes(${JSON.stringify(title)}) && document.querySelectorAll('.messages article:last-child [data-state=success]').length===${name==='get_pixel_color'?1:2}`)
    await click('allow-once')
  }
  await wait('window input confirmation',`document.querySelector('.permission')?.textContent.includes('切换到前台')`)
  await shot('colors')
  for (const expected of ['切换到前台','(80, 80)',' A 键']) {
    await confirm('window '+expected,expected,'allow-once',async()=>{
      assert.equal(fixture.exitCode,null)
      const resource=await ui("document.querySelector('.permission .path').textContent")
      assert.ok(resource.includes(title) && resource.includes(target.window_id))
      assert.equal(await ui("document.querySelectorAll('.messages article:last-child [data-state=error]').length"),0)
      if (expected==='切换到前台') {
        // CDP document focus can be true for a background WebView. Require
        // a heartbeat confirming a foreground HWND belonging to the test.
        const ready = ()=>Date.now()-fixture.activeAt<200
        if (!await ready()) {
          console.log('Waiting for foreground: 若梦兔 AI or '+title)
          await until('fixture foreground',ready,60000)
        }
        await sleep(100)
      }
      if (expected===' A 键') await wait('mouse received',()=>observed.includes('CLICK'))
    })
  }
  await wait('key received',()=>observed.includes('KEY A'))
  assert.equal(observed.match(/CLICK/g)?.length,1)
  assert.equal(observed.match(/KEY A/g)?.length,1)
  await sleep(180)
  await confirm('window capture',title)
  await complete('截图已返回')
  await wait('rendered screenshot',`document.querySelector('.window-shot')?.naturalWidth===${target.width}`)
  const corners=await ui(`(() => {
    const img=document.querySelector('.window-shot')
    const canvas=document.createElement('canvas')
    const w=canvas.width=img.naturalWidth, h=canvas.height=img.naturalHeight
    const c=canvas.getContext('2d')
    c.drawImage(img,0,0)
    return [[5,5],[w-6,5],[5,h-6],[w-6,h-6]].map(([x,y])=>Array.from(c.getImageData(x,y,1,1).data))
  })()`)
  for (const pixel of corners) assert.deepEqual(pixel,[25,49,52,255])
  await shot('automation')
  console.log('PASS enumerated fixture, focus, one real click and key event, client screenshot, multimodal input')
  await writeFile(picture,screenshot)
  round(initial,[call('view_image',{path:picture})])
  round(messages=>{
    assert.equal(results(messages,['view_image'],true)[0].width,target.width)
  },'已查看图片。')
  await submit('检查刚才保存的本地图片。')
  await confirm('view image',picture)
  await complete('已查看图片')
  round(initial,[call('capture_window',{window_id:target.window_id})])
  round(messages=>{
    assert.equal(results(messages,['capture_window'])[0].local_preview_only,true)
    assert.ok(!JSON.stringify(messages).includes('data:image'))
  },'图片仅在本机显示。')
  await submit('再截一张，仅在本地查看。')
  await confirm('local image',title,'allow-local')
  await complete('仅在本机显示')
  assert.equal(await ui("document.querySelectorAll('.window-shot').length"),3)
  await recognizeAndAct()
}

async function testInputRoutes() {
  await wait('second input receiver',()=>observed.includes('BACK_READY'))
  let front, back
  round((messages,tools)=>{
    initial(messages,tools)
    const props=tools.find(t=>t.function.name==='press_key').function.parameters.properties
    assert.equal(props.mode.default,'background')
    const chord=tools.find(t=>t.function.name==='key_chord').function.parameters
    assert.ok(chord.required.includes('mode'))
    assert.deepEqual(chord.properties.mode.enum,['foreground'])
    assert.ok(!props.backend.enum.includes('ahi') && !props.backend.enum.includes('viiper'))
  },[call('list_windows')])
  round(messages=>{
    const [list]=results(messages,['list_windows'])
    const lookup=name=>{
      const matches=list.windows.filter(w=>w.title===name)
      assert.equal(matches.length,1,'missing or ambiguous private receiver')
      assert.ok(matches[0].window_id && matches[0].width>=300 && matches[0].height>=140)
      return matches[0].window_id
    }
    front=lookup(title)
    back=lookup(title+' Back')
  },'测试目标已定位。')
  await submit('列出两个测试窗口。')
  await confirm('windows','可见窗口列表')
  await complete('测试目标已定位')

  const mouse=[
    {action:'move_mouse',x:65,y:60},
    {action:'move_mouse',x:4,y:3,relative:true,duration_ms:50},
    {action:'click_window',x:70,y:60},
    {action:'scroll_mouse',x:70,y:60,steps:-1},
    {action:'drag_mouse',from_x:115,from_y:70,to_x:168,to_y:85,duration_ms:130}
  ]
  async function runRoute(args,mode,backend) {
    const done='本次已发送 '+backend
    round(initial,[call('input_sequence',args)])
    round(messages=>{
      const [result]=results(messages,['input_sequence'])
      assert.equal(result.mode,mode)
      assert.equal(result.backend,backend)
      assert.equal(result.verified,false)
      if (mode==='background') assert.equal(result.delivery,'posted')
      assert.equal(result.completed,args.steps.length)
    },done)
    await submit('验证专用测试窗口的 '+backend+' 输入。')
    await confirm('route approval',backend,'allow-once',async()=>{
      assert.equal(fixture.exitCode,null)
      const prompt=await ui("document.querySelector('.permission').textContent")
      assert.ok(prompt.includes(mode==='background'?'后台 · window_message':'前台 · 真实键鼠'))
      assert.ok(prompt.includes(args.window_id) && prompt.includes(title))
      if(mode==='foreground') await until('foreground belongs to the test',()=>Date.now()-fixture.activeAt<250,2500)
    })
    await complete(done)
  }

  await runRoute({window_id:back,steps:[{action:'press_key',key:'A'},...mouse,
    {action:'type_text',text:'冬雪42'}]},'background','window_message')
  await wait('background text',()=>observed.includes('BACK 258 50 '))
  const signals=observed.split(/\r?\n/).filter(s=>s.startsWith('BACK '))
  for(const code of ['256 65','257 65','513 1','514 0','522','512 1','258 20908','258 38634']) {
    assert.ok(signals.some(line=>line.startsWith('BACK '+code+' ')),code)
  }
  assert.equal(new Set(signals.map(s=>s.split(' ').slice(3).join(' '))).size,1,'foreground or pointer changed')
  assert.ok(!observed.includes('BACK_ACTIVE') && !observed.includes('KEY A') && !observed.includes('CLICK'))
  console.log('PASS background key, Unicode, relative move, click, wheel, drag, stable foreground and pointer')

  round(initial,[call('input_sequence',{window_id:back,mode:'background',steps:[
    {action:'press_key',key:'K'}, {action:'key_chord',modifiers:['Ctrl'],key:'B'}]})])
  round(messages=>{
    const response=JSON.parse(messages.at(-1).content)
    assert.equal(response.ok,false)
    assert.match(response.error,/不支持组合键/)
  },'已拒绝后台组合键。')
  await submit('测试不支持的后台组合键。')
  await confirm('reject unsupported sequence','key_chord')
  await complete('已拒绝后台组合键')
  assert.ok(!observed.includes('BACK 256 75 ') && !observed.includes('DOWN K'))
  console.log('PASS rejected unsupported sequence before first key')

  async function cancellation(window_id,mode,down,up) {
    round(initial,[call('input_sequence',{window_id,mode,steps:[
      {action:'press_key',key:'J',hold_ms:4800},{action:'press_key',key:'K'}]})])
    await submit('按住期间停止 '+mode+' 测试。')
    await confirm('hold J','4800')
    await wait('J down',()=>observed.includes(down))
    const started=Date.now()
    await click('stop')
    await until('J release',()=>observed.includes(up),2000)
    const delay=Date.now()-started
    await wait('stopped',"!!document.querySelector('.messages article:last-child [data-state=stopped]')")
    await sleep(160)
    assert.ok(!observed.includes('BACK 256 75 ') && !observed.includes('DOWN K'))
    console.log('PASS '+mode+' cancellation, J released within '+delay+'ms, no K')
  }
  await cancellation(back,'background','BACK 256 74 ','BACK 257 74 ')
  if (!(Date.now()-fixture.activeAt<250)) {
    console.log('Waiting for foreground: '+title)
    await until('foreground belongs to the test',()=>Date.now()-fixture.activeAt<200,70000)
    // Restoring a minimized receiver changes its window identity. Resolve
    // the exact test window again before approving any physical input.
    round(initial,[call('list_windows')])
    round(messages=>{
      const [list]=results(messages,['list_windows'])
      const matches=list.windows.filter(w=>w.title===title)
      assert.equal(matches.length,1,'missing or ambiguous front receiver')
      const [receiver]=matches
      assert.ok(!receiver.minimized && receiver.width>=300 && receiver.height>=140)
      front=receiver.window_id
    },'已重新定位前台测试窗口。')
    await submit('重新定位刚激活的前台测试窗口。')
    await confirm('windows','可见窗口列表')
    await complete('已重新定位前台测试窗口')
  }

  await sleep(400)
  await runRoute({window_id:front,mode:'foreground',steps:[
    {action:'press_key',key:'A'},{action:'click_window',x:80,y:80},
    {action:'key_chord',modifiers:['Ctrl'],key:'B'}]},'foreground','windows_event')
  await wait('legacy shortcut',()=>observed.includes('CTRL B'))
  for(const signal of ['KEY A','CLICK','UP Left']) assert.ok(observed.includes(signal),signal)
  console.log('PASS configured Windows Event key, click, release and Ctrl+B')

  await runRoute({window_id:front,mode:'foreground',backend:'sendinput',
    steps:[...mouse,{action:'type_text',text:'冬雪42',interval_ms:20}]},'foreground','sendinput')
  await wait('unicode',()=>observed.includes('CHAR 50'))
  for(const signal of ['WHEEL -120','DRAG','CHAR 20908','CHAR 38634']) assert.ok(observed.includes(signal),signal)
  assert.equal(observed.match(/CLICK/g)?.length,3)
  console.log('PASS explicit SendInput, relative move, click, wheel, drag and Unicode')

  await cancellation(front,'foreground','DOWN J','UP J')
}

// Use the actual fixture's client pixels as the template, not a scaled UI
// thumbnail. Only the private receiver can pass the title and point checks.
async function recognizeAndAct() {
  const {window_id,width,height}=target
  const template_path=path.join(cwd,'marker.png')
  const missing=path.join(cwd,'missing.png')
  const marker=await ui(`(() => {
    const img=document.querySelector('.window-shot')
    const canvas=document.createElement('canvas')
    const w=canvas.width=img.naturalWidth, h=canvas.height=img.naturalHeight
    const c=canvas.getContext('2d')
    c.drawImage(img,0,0)
    const data=c.getImageData(0,0,w,h).data
    let l=w,t=h,r=-1,b=-1
    for(let i=0;i<data.length;i+=4) if(data[i]===255&&data[i+1]===215&&data[i+2]===0) {
      const x=i/4%w,y=Math.floor(i/4/w)
      l=Math.min(l,x);r=Math.max(r,x);t=Math.min(t,y);b=Math.max(b,y)
    }
    if(r<=l||b<=t) return null
    canvas.width=r-l+7; canvas.height=b-t+7
    c.drawImage(img,3-l,3-t)
    const image=canvas.toDataURL()
    c.fillStyle='#7F00FF'
    c.fillRect(0,0,canvas.width,canvas.height)
    return {x:l-3,y:t-3,image,absent:canvas.toDataURL()}
  })()`)
  assert.ok(marker,'missing test pattern')
  await writeFile(template_path,Buffer.from(marker.image.split(',')[1],'base64'))
  await writeFile(missing,Buffer.from(marker.absent.split(',')[1],'base64'))
  const region={x:10,y:10,width:width-20,height:height-20}
  const points=[{dx:0,dy:0,color:'#FFD700'},{dx:-1,dy:0,color:'#FF4500'},{dx:0,dy:-1,color:'#FF4500'}]
  let aim
  round(initial,[
    call('find_image',{window_id,template_path,region,tolerance:0}),
    call('find_color_pattern',{window_id,region,points,tolerance:0}),
    call('find_images',{path:picture,template_paths:[missing,template_path],similarity:0.97}),
    call('list_ocr_languages'),
  ])
  round(messages=>{
    const [image,colors,multi,languages]=results(messages,['find_image','find_color_pattern','find_images','list_ocr_languages'])
    assert.ok(image.found&&colors.found)
    assert.deepEqual([image.x,image.y,image.score],[marker.x,marker.y,1])
    assert.deepEqual([colors.x,colors.y],[marker.x+3,marker.y+3])
    assert.deepEqual(multi.targets.map(t=>[t.index,t.found]),[[0,false],[1,true]])
    assert.ok(multi.found)
    assert.ok(languages.languages.some(l=>/^en/i.test(l.tag)))
    assert.ok(languages.languages.some(l=>/^zh/i.test(l.tag)))
    aim={x:image.center_x,y:image.center_y}
    assert.ok(aim.x>10&&aim.x<width/3&&aim.y>10&&aim.y<height/2)
    console.log('PASS template and multi-point matches at original client coordinates, two templates on file, missing target')
  },[
    call('read_text',{path:picture,language:'zh-CN'}),
    call('find_text',{window_id,text:'83[7]2',regex:true,language:'en-US',region}),
    call('read_text',{window_id,language:'en-US'}),
  ])
  round(messages=>{
    const [zh,en,local]=results(messages,['read_text','find_text','read_text'])
    assert.ok(zh.text.replace(/\s/g,'').includes('若梦兔'),zh.text)
    assert.ok(en.found,JSON.stringify(en))
    const hit=en.matches[0]
    assert.equal(hit.text,'8372')
    assert.ok(hit.center_x>width/2&&hit.center_y>height/2&&hit.center_x<width&&hit.center_y<height)
    assert.deepEqual(local,{local_preview_only:true})
    assert.ok(!JSON.stringify(messages).includes('data:image'))
    console.log('PASS local Chinese and English OCR, regex and window coordinates, private text preview without sending image bytes')
  },'已在本机定位图标并识别中英文，未向模型发送图片。')
  await submit('在测试窗口找出金色图标，检查多个模板并识别中英文。')
  for (const name of ['查找图片','多点找色','批量查找图片','列出 OCR 语言','识别文字','查找文字']) await confirm(name,name)
  await confirm('local OCR','识别文字','allow-local')
  await complete('未向模型发送图片')
  await ui("for (const n of document.querySelectorAll('.messages article:last-child details')) if(n.textContent.includes('识别文字')) n.open=true; true")
  await shot('recognition')

  const steps=[
    {action:'move_mouse',...aim},
    {action:'move_mouse',relative:true,x:4,y:3,duration_ms:100},
    {action:'click_window',...aim},
    {action:'wait',milliseconds:100},
    {action:'scroll_mouse',...aim,steps:-1},
    {action:'drag_mouse',from_x:aim.x,from_y:aim.y,to_x:aim.x+70,to_y:aim.y+20,duration_ms:230},
    {action:'wait',milliseconds:100},
    {action:'key_chord',modifiers:['Ctrl'],key:'B'},
    {action:'type_text',text:'冬雪42',interval_ms:45},
  ]
  round(initial,[call('input_sequence',{window_id,steps})])
  round(messages=>assert.equal(results(messages,['input_sequence'])[0].completed,steps.length),'已按识别位置完成输入。')
  await submit('在刚才找到的图标处执行测试窗口的键鼠序列。')
  await confirm('sequence','冬雪42','allow-once',async()=>{
    assert.equal(fixture.exitCode,null)
    assert.match(await ui("document.querySelector('.permission').textContent"),/drag_mouse/)
    await shot('sequence')
  })
  await complete('已按识别位置完成输入')
  await wait('typed unicode',()=>observed.includes('CHAR 50'))
  for (const signal of ['DRAG','WHEEL -120','CTRL B',...Array.from('冬雪42',c=>'CHAR '+c.charCodeAt(0))]) assert.ok(observed.includes(signal),observed)
  assert.equal(observed.match(/CLICK/g)?.length,3)
  console.log('PASS matched center to physical click, relative motion, wheel, drag, Ctrl+B and Unicode input')
  round(initial,[call('input_sequence',{window_id,steps:[{action:'press_key',key:'J',hold_ms:4800},{action:'press_key',key:'K'}]})])
  await submit('测试按住按键期间停止。')
  await confirm('sequence cancellation','4800')
  await wait('held J',()=>observed.includes('DOWN J'))
  const started=Date.now()
  await click('stop')
  await until('release after cancellation',()=>observed.includes('UP J'),2000)
  await wait('sequence stopped',`!!document.querySelector('.messages article:last-child [data-state=stopped]')`)
  await sleep(180)
  assert.ok(!observed.includes('DOWN K'),observed)
  console.log('PASS cancellation while held, observed J release, no next key (checked within '+(Date.now()-started)+'ms)')
}
