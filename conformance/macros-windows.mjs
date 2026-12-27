// No AI endpoint, chat tools or user plugins. Use a temporary profile and the
// installed MCP services, with input confined to our private background window.
import assert from 'node:assert/strict'
import {execFileSync,spawn} from 'node:child_process'
import {randomUUID} from 'node:crypto'
import {once} from 'node:events'
import {existsSync} from 'node:fs'
import {mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {createInterface} from 'node:readline'
import {getTargets,launch,nativeWindow,root,setValue,sleep,startProcess,until} from './windows.mjs'
import {chatTools,macroActions} from './mcp-interop.mjs'

const playbackOnly=process.env.RMT_MACRO_PLAYBACK_ONLY==='1'
const port=9389
const temp=await mkdtemp(path.join(os.tmpdir(),'rmt-macros-'))
const home=path.join(temp,'workbench'), user=path.join(temp,'user')
const library=path.join(home,'macros','library.json')
const output=playbackOnly?temp:path.join(root,'dist','screenshots')
const half=path.join(temp,'小图标.png')
const marker=path.join(temp,'图标.png'), absent=path.join(temp,'未命中.png')
const title='RMT Macro '+randomUUID().slice(0,12)
const expression='(23 + 8) * 17'
const text='若梦兔42'
const data=async file=>JSON.parse(await readFile(file,'utf8'))
const put=(file,value)=>writeFile(file,JSON.stringify(value,null,2))
let app,fixture,ready=false
const signals=[]

function tool(server,rawName,title,args,saveAs='') {
  return {id:randomUUID(),kind:'tool',plugin:'rmt-'+server,server,rawName,title,args,saveAs,disabled:false}
}
const window_id={$window:title}
const input=(rawName,label,args)=>tool('input',rawName,label,{window_id,mode:'background',backend:'window_message',...args})
const key=(key,hold_ms=0)=>input('press_key','按下按键',{key,hold_ms})
const macro=(name,steps)=>({id:randomUUID(),kind:'macro',name,parent:null,steps})
const typing=macro('后台输入与等待',[
  input('type_text','输入文字',{text}),tool('basic','wait','等待',{milliseconds:180}),
  {...key('K'),disabled:true},key('Enter')
])
const cancel=macro('停止时释放按键',[key('J',4800),key('K')])
const debugInput=macro('调试暂停与释放',[key('H',1200),key('K')])
const resize=macro('调整窗口后重新定位',[
  tool('desktop','resize_window','调整窗口大小',{window_id,width:490,height:260}),
  tool('desktop','get_window_info','读取新窗口信息',{window_id},'窗口'),
  {id:randomUUID(),kind:'return',value:[{$var:'窗口.width'},{$var:'窗口.height'}]}
])
const background=macro('后台计算',[
  tool('basic','wait','等待',{milliseconds:1700}),
  tool('basic','calculate','计算',{expression:'27 * 31'})
])
const vision=(name,template_path)=>macro(name,[
  tool('vision','find_image','查找图片',{window_id,template_path,tolerance:0},'图标'),
  {id:randomUUID(),kind:'if',left:'图标.found',op:'eq',right:true,disabled:false,
    then:[input('click_window','点击窗口',{x:{$var:'图标.center_x'},y:{$var:'图标.center_y'}})],
    else:[key('N')]}
])
const miss=vision('未命中时走另一分支',absent)
const scaled=macro('同帧缩放查找',[
  tool('vision','find_scaled_image','多尺度找图',{window_id,template_path:half,scales:[1,2],tolerance:0},'图标'),
  {id:randomUUID(),kind:'return',value:['scale','center_x','center_y'].map(key=>({$var:'图标.'+key}))}
])

async function prepare() {
  process.env.HOME=process.env.USERPROFILE=user
  process.env.HOMEDRIVE=path.parse(user).root.slice(0,-1)
  process.env.HOMEPATH=user.slice(process.env.HOMEDRIVE.length)
  process.env.APPDATA=path.join(user,'AppData','Roaming')
  process.env.LOCALAPPDATA=path.join(user,'AppData','Local')
  process.env.TEMP=process.env.TMP=process.env.TMPDIR=path.join(user,'AppData','Local','Temp')
  const chats=path.join(home,'ai','chats')
  for (const dir of [process.env.APPDATA,process.env.TEMP,path.dirname(library),chats,output])
    await mkdir(dir,{recursive:true})
  const id=randomUUID(),now=Date.now()
  await put(path.join(chats,id+'.json'),{id,created:now,updated:now,title:'图像识别与窗口操作',
    messages:[{role:'user',content:'如何在窗口里查找图标？'}]})
  await put(library,{version:1,items:[typing,miss,cancel,background,debugInput,resize,scaled]})
}

async function receiver() {
  const compiler=path.join(process.env.SystemRoot,'Microsoft.NET','Framework64','v4.0.30319','csc.exe')
  const exe=path.join(temp,'MacroReceiver.exe')
  execFileSync(compiler,['/nologo','/target:winexe','/out:'+exe,path.join(root,'conformance','MacroReceiver.cs')],
    {windowsHide:true,timeout:15000})
  fixture=spawn(exe,[title,marker,absent,half],{stdio:['ignore','pipe','inherit']})
  createInterface({input:fixture.stdout}).on('line',line=>{
    if(line==='READY') ready=true
    else signals.push(line.split(' ').map(Number))
  })
  await until('test window ready',()=>ready||fixture.exitCode!==null)
  assert.ok(ready)
}

const ui=expr=>app.main.eval(expr)
const role=name=>'[data-role="'+name+'"]'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const visible=selector=>'[...document.querySelectorAll('+JSON.stringify(selector)+')].find(e=>!e.disabled&&!e.closest("[inert]")&&e.getClientRects().length)'
async function click(name,selector=role(name)) {
  await app.main.wait('!!'+visible(selector),{label:name})
  await ui(visible(selector)+'.click(); true')
}
async function shot(name) {
  if(playbackOnly)return
  await sleep(150)
  const {result}=await app.main.send('Page.captureScreenshot',{format:'png'})
  await writeFile(path.join(output,'macro-'+name+'.png'),Buffer.from(result.data,'base64'))
}
async function start() {
  assert.equal((await getTargets(port)).length,0)
  app=await launch({home,port})
  assert.equal(await ui(el(role('tool-toggle'))+'.getAttribute("aria-pressed")'),'false')
  assert.ok(!existsSync(path.join(home,'ai','settings.json')))
}
async function sharedNavigation() {
  const existing='[data-macro-id="'+typing.id+'"]'
  const chat=visible(role('chat-item')),composer=visible(role('composer'))
  const library=visible(role('macro-library-toggle')),recent=visible(role('recent-toggle'))
  const side=visible('#workbench-side'),tools=visible(role('chat-tools-tab'))
  const actions=visible(role('macro-actions-tab')),plugins=visible('#side-plugins')
  await app.main.wait('!!'+composer+' && !!'+chat+' && !!'+visible(existing),{label:'chat history and macro library together'})
  await app.main.wait('!!'+tools+' && !!'+side+' && !'+actions,{label:'workbench tools in chat'})
  const position=selector=>el(selector)+'.getBoundingClientRect()'
  const column=['macro-new','macro-library-toggle'].map(role).concat(existing,role('recent-toggle'),role('chat-item'))
  for(const [i,item] of column.slice(1).entries()){
    assert.ok(await ui(position(column[i])+'.bottom <= '+position(item)+'.top'),column[i]+' above '+item)
  }
  assert.ok(await ui(position('main')+'.right <= '+position('#workbench-side')+'.left'),'workbench sidebar to right of chat')
  await shot('chat')
  const calc='input[data-side-tool="calculate"]',wait='input[data-side-tool="wait"]'
  await click('select calculator in sidebar',calc)
  await setValue(app.main,role('chat-tool-search'),'等待')
  assert.ok(await ui('!'+visible(calc)+' && !!'+visible(wait)))
  await click('select filtered tool',wait)
  await setValue(app.main,role('chat-tool-search'),'')
  await click('side-tool-manage')
  await app.main.wait('!!'+visible('#tool-menu:popover-open input[data-tool="wait"]'))
  const names=await ui('[...document.querySelectorAll("#tool-menu input[data-tool]")].map(t=>t.dataset.tool)')
  assert.deepEqual(names.sort(),chatTools,'chat must expose each non-flow tool exactly once')
  assert.ok(await ui(el('input[data-tool="calculate"]')+'.checked && '+el('input[data-tool="wait"]')+'.checked'))
  await click('remove via tool menu','input[data-tool="wait"]')
  await ui('document.querySelector("#tool-menu").hidePopover();true')
  assert.ok(await ui('!'+el(wait)+'.checked && '+el(calc)+'.checked'))
  await click('clear last tool',calc)
  assert.equal(await ui(el(role('tool-toggle'))+'.ariaPressed'),'false')
  console.log('PASS shared tool selection, filtering and clearing')

  await click('macro-library-toggle')
  assert.ok(await ui(library+'.ariaExpanded==="false" && !'+visible(existing)+' && !!'+chat),'collapse library independently')
  await click('recent-toggle')
  assert.ok(await ui(recent+'.ariaExpanded==="false" && !'+chat+' && !'+visible(existing)),'both groups collapsed')
  await click('macro-library-toggle')
  assert.ok(await ui(library+'.ariaExpanded==="true" && !!'+visible(existing)+' && !'+chat),'expand only the library')
  await ui(el(role('search'))+'.focus();true')
  await setValue(app.main,role('search'),'图像识别')
  await app.main.wait(recent+'.ariaExpanded==="true" && !!'+chat+' && !!'+visible(existing),{label:'search reopens recent chats'})
  await setValue(app.main,role('search'),'')
  console.log('PASS library above recent chats, independent collapse, search restores recent chats')

  await click('side-plugins-tab')
  await app.main.wait('!!'+plugins,{label:'plugins in chat'})
  await shot('plugins')
  await click('chat-tools-tab')
  await click('right-sidebar-toggle')
  assert.ok(await ui('!'+side),'hide right sidebar in chat')
  await click(typing.name,existing)
  await app.main.wait(visible(role('macro-title'))+'?.textContent.trim()==='+JSON.stringify(typing.name))
  assert.ok(await ui('!!'+chat+' && !'+composer+' && !'+side),'sidebar stays closed entering a macro')
  await click('right-sidebar-toggle')
  await app.main.wait('!!'+side+' && !!'+actions+' && !'+tools,{label:'macro panels in workbench sidebar'})
  await click('side-plugins-tab')
  await app.main.wait('!!'+plugins,{label:'plugins in macro editor'})
  await click('macro-actions-tab')
  await click('chat-item')
  await app.main.wait('!!'+composer+' && !!'+visible('.messages .user')+' && !!'+side+' && !!'+tools+' && !'+actions)
  await click(typing.name,existing)
  await click('new-chat')
  await app.main.wait('!!'+composer+' && !'+visible('.messages .user')+' && !!'+visible(existing))
  console.log('PASS shared right sidebar, plugin tab and panel visibility across chat and macro navigation')
}
async function addCalculation() {
  await click('macro-library-toggle')
  await click('macro-new')
  await app.main.wait(visible(role('macro-library-toggle'))+'.ariaExpanded==="true" && !!'+visible('[data-macro-id][aria-current=true]'),
    {label:'new macro reveals library and selected row'})
  await click('macro-add')
  const action='[data-macro-tool="calculate"]'
  const search=visible(role('macro-search'))
  await app.main.wait('!!'+search)
  await click('right-sidebar-toggle')
  await app.main.wait('!'+search+' && !'+visible(role('macro-actions-tab')))
  await click('right-sidebar-toggle')
  await app.main.wait('!!'+search+' && !!'+visible(action))
  const actions=await ui('[...document.querySelectorAll("[data-macro-tool]")].map(b=>b.dataset.macroTool)')
  const builtins=['if','variable','while','try','break','continue','return','call','task-wait','task-query','task-pause','task-resume','task-stop','group','comment','target']
  assert.deepEqual(actions.sort(),[...macroActions,...builtins].sort(),'each macro action and flow should appear exactly once')
  assert.ok(await ui(visible(role('macro-add'))+'.getBoundingClientRect().right <= '+search+'.getBoundingClientRect().left'),
    'actions should appear to the right of the editor')
  await shot('actions')
  await setValue(app.main,role('macro-search'),'计算')
  await click('calculate',action)
  const field='input[data-param="expression"],textarea[data-param="expression"]'
  await app.main.wait('!!'+visible(field))
  assert.equal(await ui(search+'?.value'),'','action search should reset after inserting a step')
  await setValue(app.main,field,expression)
  await ui(el(field)+'.blur();true')
  await shot('editor')
  const card='.mc-steps .mc-card'
  const original=await ui(el(card)+'.dataset.nodeId')
  await click('复制',card+' button[title="复制步骤"]')
  await click('禁用副本','.mc-group:nth-child(2) button[title="禁用步骤"]')
  await click('上移副本','.mc-disabled button[title="上移"]')
  assert.notEqual(await ui(el(card)+'.dataset.nodeId'),original)
  await click('删除副本','.mc-disabled button[title="删除步骤"]')
  assert.equal(await ui(el(card)+'.dataset.nodeId'),original)
  await ui(visible(role('macro-save'))+'?.click();true')
  const saved=await until('saved calculation',async()=>{
    const book=await data(library)
    return book.items.find(item=>item.steps?.length===1&&item.steps[0].id===original&&item.steps[0].args.expression===expression)
  })
  const step=saved.steps[0]
  assert.equal(step.server,'basic')
  assert.equal(step.rawName,'calculate')
  assert.equal(step.args.expression,expression)
  return saved
}

// Build the cross-plugin case through the real forms, including the current
// window picker and variable/field binding. Only the miss case is preloaded.
async function addVision() {
  const name='查找并点击图标'
  await click('macro-folder')
  await setValue(app.main,'#action input','窗口自动化')
  await click('macro-rename-ok')
  await click('macro-new')
  await click('macro-title')
  await setValue(app.main,'#action input',name)
  await click('macro-rename-ok')
  await click('macro-add')
  await click('find_image','[data-macro-tool="find_image"]')
  const param=(action,key)=>'[data-action="'+action+'"] [data-param="'+key+'"]'
  await click('choose window',param('find_image','window_id')+' + .mf-pick')
  await click('macro-once')
  const pick='[...document.querySelectorAll("#macro-pop[open] .mc-choices button")].find(b=>b.title==='+JSON.stringify(title)+')'
  await app.main.wait('!!'+pick,{label:'fixture among enumerated windows'})
  await ui(pick+'.click(); true')
  await app.main.wait(el(param('find_image','window_id'))+'.value==='+JSON.stringify(title))
  await setValue(app.main,param('find_image','template_path'),marker)
  await setValue(app.main,role('macro-variable'),'图标')
  await click('collapse image','[data-action=find_image] [data-role=macro-expand]')
  // The visible right sidebar also appends directly without opening a picker.
  await click('condition','[data-macro-tool="if"]')
  assert.equal(await ui(el(role('macro-condition-left'))+'.value'),'图标.found')
  await click('collapse condition','[data-action=if] [data-role=macro-expand]')
  await click('macro-branch-add')
  assert.ok(await ui(visible('.ms-target')+'?.textContent.includes("满足条件")'),'branch insertion target')
  await click('click_window','[data-macro-tool="click_window"]')
  assert.ok(await ui('!'+visible('.ms-target')),'return to main flow after insertion')
  for(const [key,value] of Object.entries({mode:'background',backend:'window_message',window_id:title})){
    assert.equal(await setValue(app.main,param('click_window',key),value),value)
  }
  for(const key of ['x','y']){
    const field='图标.center_'+key
    await click('bind '+key,'[data-action=click_window] [data-bind="'+key+'"]')
    const selector=param('click_window',key)
    assert.equal(await ui('[...'+el(selector)+'.list.options].some(o=>o.value==='+JSON.stringify(field)+')'),true)
    await ui(el(selector)+'.focus();true')
    await click('macro-vars-tab')
    await click('insert '+field,'[data-var-path="'+field+'"]')
    assert.equal(await ui(el(selector)+'.value'),field)
  }
  await click('macro-actions-tab')
  const geometry=await ui(`(() => {
    const card=document.querySelector('[data-action=click_window]')
    const panel=document.querySelector('.ms-results')
    panel.scrollTop=panel.scrollHeight
    card.scrollIntoView({block:'nearest'})
    return {height:card.offsetHeight,overflow:card.scrollWidth-card.clientWidth,
      fields:[...card.querySelectorAll('[data-param]')].map(f=>f.dataset.param)}
  })()`)
  assert.deepEqual(geometry.fields,['window_id','x','y','button','count','mode','backend','hold_ms','interval_ms'])
  assert.ok(geometry.height<320 && geometry.overflow===0,JSON.stringify(geometry))
  await shot('parameters')
  console.log('PASS compact click parameters, height '+geometry.height+' CSS px')
  await click('collapse click','[data-action=click_window] [data-role=macro-expand]')
  const created=await until('saved UI-built image action',async()=>{
    const book=await data(library)
    return book.items.find(it=>it.name===name&&it.steps[1]?.then?.[0]?.args?.y?.$var==='图标.center_y')
  })
  assert.ok(created.parent)
  const clickArgs=created.steps[1].then[0].args
  assert.equal(clickArgs.mode,'background')
  assert.equal(clickArgs.backend,'window_message')
  assert.deepEqual(clickArgs.window_id,window_id)
  assert.deepEqual(created.steps[0].args.window_id,window_id)
  await click('macro-vars-tab')
  for(const key of ['found','center_x','center_y']) {
    await app.main.wait('!!'+visible('[data-var-path="图标.'+key+'"]'),{label:'output field 图标.'+key})
  }
  await shot('flow')
  await click('macro-actions-tab')
  await app.main.wait('!!'+visible(role('macro-search')))
  console.log('PASS right sidebar collapse, reopen, action search and variable output fields')
  console.log('PASS folder, rename, picker, condition mapping and typed coordinate binding through the editor')
  return created
}

const signal=(msg,key)=>signals.find(s=>s[1]===msg&&s[2]===key)
const status=el(role('macro-status'))
async function runInTray(){
  await click(background.name,'[data-macro-id="'+background.id+'"]')
  await click('macro-run')
  await app.main.wait(status+'.dataset.state==="running"')
  await click('hide to tray','.window-close[title="隐藏到系统托盘"]')
  await until('native window hidden',()=>nativeWindow(app)==='hidden')
  await app.main.wait(status+'.dataset.state==="success" && document.querySelector(".mc-log").textContent.includes("837")')
  assert.equal(nativeWindow(app),'hidden')
  const wake=startProcess({home,port:9388})
  try {
    await until('launcher exits',()=>wake.child.exitCode!==null,8000)
    assert.equal(wake.child.exitCode,0,'second launch wakes current window')
  } finally { if(wake.child.exitCode===null)wake.child.kill() }
  await until('same window restored',()=>nativeWindow(app)==='visible')
  assert.equal(await ui(el(role('macro-title'))+'.textContent'),background.name)
  console.log('PASS closing to tray kept macro running, 27 × 31 = 837, relaunch restored the original window')
}
async function run(item,stop=false) {
  await click(item.name,'[data-macro-id="'+item.id+'"]')
  await click('macro-run')
  const start=Date.now()
  let stoppedAt,approvals=0
  while(Date.now()-start<18000) {
    const state=await ui('(()=>{const button='+visible(role('macro-once'))+
      ';return {state:'+status+'?.dataset.state,text:'+status+'?.textContent,prompt:button?.parentElement?.parentElement?.textContent}})()')
    if(fixture) assert.equal(fixture.exitCode,null,'test window exited')
    if(stop && !stoppedAt && signal(256,74)) {
      stoppedAt=Date.now()
      await click('macro-stop')
    } else if(state.prompt) {
      if(item===typing&&!approvals) {
        await click('chat-item')
        await app.main.wait('!!'+visible(role('composer'))+' && !!'+visible(role('macro-live')))
        await click('macro-live')
        await app.main.wait('!!'+visible(role('macro-once'))+' && !'+visible(role('composer')))
        console.log('PASS switched to chat and resumed the pending macro approval')
      }
      assert.ok(!state.prompt.includes('前台 · 真实键鼠'),'test requires background input')
      if(state.prompt.includes('后台 · window_message')) assert.ok(state.prompt.includes(title))
      assert.ok(++approvals<=12,'too many requests')
      await click('macro-once')
    } else if(['error','success','stopped'].includes(state.state)) {
      assert.equal(state.state,stop?'stopped':'success',item.name+' '+state.text)
      if(fixture) assert.ok(approvals>0,'input executed without consent')
      if(stop) assert.ok(stoppedAt)
      return stoppedAt
    }
    await sleep(45)
  }
  throw Error('Macro timeout '+item.name)
}

async function debugRelease(){
  await click(debugInput.name,'[data-macro-id="'+debugInput.id+'"]')
  await click('macro-debug')
  await click('macro-debug-continue')
  await click('macro-once') // Resolve the window.
  await app.main.wait(el('.mc-prompt')+'.textContent.includes("后台 · window_message")')
  assert.ok(await ui(el('.mc-prompt')+'.textContent.includes('+JSON.stringify(title)+')'))
  await click('macro-once')
  await until('H pressed',()=>signal(256,72))
  await click('macro-debug-pause')
  await app.main.wait(status+'.dataset.state==="paused"')
  await until('H released before debugging the next step',()=>signal(257,72),1000)
  assert.ok(!signal(256,75))
  assert.equal(await ui('document.querySelector("[data-debug-paused=true]").dataset.nodeId'),debugInput.steps[1].id)
  await shot('debug')
  await click('macro-stop')
  await app.main.wait(status+'.dataset.state==="stopped"')
  assert.ok(!signal(256,75))
  console.log('PASS debug approval and pause after background H release, stop before K')
}

async function editorAndTray(){
  await sharedNavigation()
  const saved=await addCalculation()
  await app.close()
  app=undefined
  await start()
  await run(saved)
  await app.main.wait('[...document.querySelectorAll("[data-role=macro-result]")].some(e=>e.textContent.includes("527"))')
  await shot('result')
  console.log('PASS UI search, copy, disable, move, delete, save/restart and result 527 without AI')
  await runInTray()
}

try {
  await prepare()
  await start()
  if(!playbackOnly)await editorAndTray()
  await receiver()
  await run(typing)
  await until('Enter up',()=>signal(257,13))
  const chars=signals.filter(s=>s[1]===258)
  assert.equal(String.fromCharCode(...chars.map(s=>s[2])),text)
  const gap=signal(256,13)[0]-chars.at(-1)[0]
  assert.ok(gap>=155,'expected wait between text and Enter')
  assert.ok(!signal(256,75),'disabled step ran')
  console.log('PASS unicode background text, '+gap+'ms before Enter, disabled step skipped')

  await ui("import('./protocol.js').then(({runtimeEvents})=>runtimeEvents.addEventListener('macro.done',({detail})=>{window.scaledHit=detail.returnValue},{once:true}))")
  await run(scaled)
  assert.deepEqual(JSON.parse(await ui('window.scaledHit')),[2,81,43])
  console.log('PASS multi-scale template hit at 2x in a private background window')

  await run(await addVision())
  await until('click released',()=>signal(514,0))
  assert.deepEqual(signals.filter(s=>[513,514].includes(s[1])).map(s=>s.slice(1)),[[513,1,81,43],[514,0,81,43]])
  assert.ok(!signal(256,78))
  await shot('vision')
  await run(miss)
  await until('else branch',()=>signal(257,78))
  assert.equal(signals.filter(s=>s[1]===513).length,1)
  console.log('PASS real template match, variable binding, click at (81,43), miss ran only the other branch')

  const stoppedAt=await run(cancel,true)
  await until('J released',()=>signal(257,74),2000)
  const delay=Date.now()-stoppedAt
  await sleep(180)
  assert.ok(delay<2000)
  assert.ok(!signal(256,75),'another input ran after Stop')
  assert.ok(signals.every(s=>Number.isFinite(s[0])),'background receiver became active')
  assert.ok(!existsSync(path.join(home,'ai','settings.json')))
  await shot('stopped')
  console.log('PASS Stop, key released within '+delay+'ms, no subsequent input or focus change')
  await debugRelease()
  await ui("import('./protocol.js').then(({runtimeEvents})=>runtimeEvents.addEventListener('macro.done',({detail})=>{window.dimensions=detail.returnValue},{once:true}))")
  await run(resize)
  assert.deepEqual(JSON.parse(await ui('window.dimensions')),[490,260])
  console.log('PASS macro resolves a new window ID after resize and reads the actual dimensions')
} catch (error) {
  if(app) {
    console.error('Macro status:',await ui(status+'?.textContent').catch(()=>null))
  }
  throw error
} finally {
  if(fixture?.exitCode===null) {
    const ended=once(fixture,'exit')
    fixture.kill()
    await Promise.race([ended,sleep(1500)])
  }
  if(app) await app.close()
  await rm(temp,{force:true,recursive:true,maxRetries:10,retryDelay:300})
}
