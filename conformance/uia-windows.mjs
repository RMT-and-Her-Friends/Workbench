// Real macro worker and UI Automation provider. Only a loopback model stub.
import assert from 'node:assert/strict'
import {execFileSync,spawn} from 'node:child_process'
import {randomUUID} from 'node:crypto'
import {once} from 'node:events'
import {copyFile,mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:http'
import os from 'node:os'
import path from 'node:path'
import {createInterface} from 'node:readline'
import {getTargets,launch,root,setValue,sleep,until} from './windows.mjs'

const port=9404
const temp=await mkdtemp(path.join(os.tmpdir(),'rmt-uia-'))
const home=path.join(temp,'profile')
const template=path.join(temp,'locator.png')
const title='RMT UIA '+randomUUID()
const secret=randomUUID()
const text='若梦兔 42'
const signals=[]
const requests=[]
const model=createServer(async(req,res)=>{
  const chunks=[]
  for await(const chunk of req)chunks.push(chunk)
  const body=JSON.parse(Buffer.concat(chunks))
  requests.push(body)
  const payload=body.messages.at(-1).content
  const context=JSON.parse(typeof payload==='string'?payload:payload[0].text)
  const id=context.candidates.find(c=>c.title.includes('secondButton'))?.id
  const content=JSON.stringify({summary:'目标已改名',suggestions:[{id,reason:'目标分组中的按钮'}]})
  res.writeHead(200,{'Content-Type':'text/event-stream'})
  res.end('data: '+JSON.stringify({choices:[{index:0,delta:{content},finish_reason:null}]})+'\n\ndata: [DONE]\n\n')
})
let fixture,app

async function receiver(){
  const framework=path.join(process.env.SystemRoot,'Microsoft.NET','Framework64','v4.0.30319')
  const exe=path.join(temp,'UiaReceiver.exe')
  execFileSync(path.join(framework,'csc.exe'),['/nologo','/target:winexe','/out:'+exe,
    '/lib:'+path.join(framework,'WPF'),
    '/reference:WindowsBase.dll,PresentationCore.dll,PresentationFramework.dll,System.Xaml.dll,UIAutomationTypes.dll,System.Drawing.dll,System.Windows.Forms.dll',
    path.join(root,'conformance','UiaReceiver.cs')],{windowsHide:true,timeout:15000})
  fixture=spawn(exe,[title,secret,...(process.env.RMT_TARGET_DESKTOP==='1'?[template]:[])],{stdio:['ignore','pipe','inherit']})
  createInterface({input:fixture.stdout}).on('line',line=>signals.push(line))
  await until('WPF receiver',()=>signals.length||fixture.exitCode!==null)
  assert.equal(signals.shift(),'READY')
}

const tool=(rawName,args={})=>({id:randomUUID(),kind:'tool',plugin:'rmt-uia',server:'uia',
  rawName,title:rawName,args:{window_id:{$window:title},...args}})
const macro=(name,...steps)=>({id:randomUUID(),kind:'macro',name,parent:null,steps})
const button={name:'Apply',control_type:'Button'}
const scoped={...button,parent_name:'Destination',parent_id:'second'}
const inspect=macro('检查控件树',tool('find_control',scoped),
  tool('find_control',{...scoped,parent_id:'first'}),tool('find_control',{automation_id:'secret'}))
const denied=macro('拒绝调用',tool('invoke_control',scoped))
const ambiguous=macro('确认时出现同名窗口',tool('invoke_control',scoped))
const target=macro('定位测试')
const broken=macro('修复定位',tool('set_control_value',{automation_id:'message',value:'before'}),
  tool('invoke_control',{name:'Old Apply'}),tool('set_control_value',{automation_id:'message',value:'after'}))
broken.steps[1].note='private-note-81539'
const child=macro('子宏中的定位',{id:'same',kind:'target',scope:'window',windowTitle:title,
  locators:[{type:'control',args:{name:'Old Apply'}}]})
const parent=macro('调试子宏',{id:'same',kind:'call',macroId:child.id,args:{}})
const actions=macro('写入并调用',tool('set_control_value',{automation_id:'message',control_type:'Edit',value:text}),
  tool('invoke_control',scoped))
const failures=[
  [macro('同名查找',tool('find_control',button)),/多个控件/],
  [macro('同名调用',tool('invoke_control',button)),/多个控件/],
  [macro('不存在',tool('invoke_control',{automation_id:'absent'})),/未找到/],
  [macro('禁用按钮',tool('invoke_control',{automation_id:'disabled'})),/禁用/],
  [macro('只读输入框',tool('set_control_value',{automation_id:'locked',value:'blocked'})),/只读/],
  [macro('密码框',tool('set_control_value',{automation_id:'secret',value:'blocked'})),/未找到/]
]

const ui=expression=>app.main.eval(expression)
async function click(selector){
  const el='document.querySelector('+JSON.stringify(selector)+')'
  await app.main.wait(el+'?.getClientRects().length && !'+el+'.disabled && !'+el+'.closest("[inert]")')
  await ui(el+'.click();true')
}
async function picker(){
  await click('[data-macro-id="'+actions.id+'"]')
  const card='[data-action=invoke_control]'
  const pick=card+' [data-role=macro-pick-control]'
  await app.main.wait('document.querySelector("'+card+'")')
  if(!await ui('document.querySelector("'+pick+'")?.getClientRects().length'))
    await click(card+' [data-role=macro-expand]')
  await ui('window.trace={events:[]};true')
  await click(pick)
  for(const name of ['list_windows','list_controls']){
    await app.main.wait('trace.events.at(-1)?.step.name==="'+name+'" && trace.events.at(-1)?.step.state==="approval"')
    await click('[data-role=macro-once]')
  }
  const search='#macro-pop[open] [data-role=macro-control-search]'
  const options='#macro-pop[open] [data-role=macro-control-option]'
  await app.main.wait('document.querySelector("'+search+'")?.getClientRects().length')
  // The picker receives all entries. A normal run's display preview can be clipped.
  const tree=await ui('trace.events.find(e=>Array.isArray(e.controls))')
  assert.equal(tree.truncated,false)
  const buttons=tree.controls.filter(c=>c.control_type==='Button'&&c.name==='Apply')
  assert.deepEqual(buttons.map(c=>c.automation_id).sort(),['firstButton','secondButton'])
  assert.equal(tree.controls.find(c=>c.automation_id==='disabled')?.enabled,false)
  assert.equal(tree.controls.find(c=>c.automation_id==='message')?.can_set_value,true)
  assert.equal(tree.controls.find(c=>c.automation_id==='ready')?.checked,true)
  assert.equal(tree.controls.find(c=>c.automation_id==='locked')?.can_set_value,false)
  assert.ok(!tree.controls.some(c=>c.automation_id==='secret'||c.name==='Secret'))
  assert.ok(!JSON.stringify(tree).includes(secret))
  assert.ok(await ui('document.querySelector("'+options+'[data-automation-id=disabled]").disabled'))
  assert.equal(await ui('!!document.querySelector("'+options+'[data-automation-id=secret]")'),false)
  await click('[data-role=macro-control-full]')
  assert.ok(!await ui('document.querySelector("'+options+'[data-automation-id=secondButton]").disabled'))
  if(process.env.RMT_UIA_SHOTS==='1'){
    const {result}=await app.main.send('Page.captureScreenshot',{format:'png'})
    await writeFile(path.join(root,'target','uia-picker.png'),Buffer.from(result.data,'base64'))
  }
  await ui('(()=>{const s=document.querySelector("'+search+'");s.value="secondButton";s.dispatchEvent(new Event("input"))})()')
  assert.equal(await ui('document.querySelectorAll("'+options+':not([hidden])").length'),1)
  await click(options+'[data-automation-id=secondButton]')
  await app.main.wait('document.querySelector("'+card+' [data-param=automation_id]")?.value==="secondButton"')
  const chain=JSON.parse(await ui('document.querySelector("'+card+' [data-param=ancestors]").value'))
  assert.ok(chain.length)
  assert.equal(chain.at(-1).automation_id,'second')
  for(const [key,value] of Object.entries(scoped))
    assert.equal(await ui('document.querySelector("'+card+' [data-param='+key+']").value'),value)
  assert.ok(await ui('document.querySelector("'+card+'").scrollWidth<=document.querySelector("'+card+'").clientWidth'))
  await click(card+' [data-role=macro-adopt-definition]')
  await until('persisted reviewed control path',async()=>{
    const {items}=JSON.parse(await readFile(path.join(home,'macros','library.json'),'utf8'))
    const selected=items.find(m=>m.id===actions.id).steps.find(s=>s.rawName==='invoke_control')
    return !!selected.definition&&selected.args.ancestors?.at(-1)?.automation_id==='second'
  })
  assert.deepEqual(signals,[])
  console.log('PASS UIA picker, filtering, disabled states, reviewed control path and persistence without input')
}
async function run(item,expectedError,beforeApproval){
  await click('[data-macro-id="'+item.id+'"]')
  await ui('window.trace={events:[]};true')
  await click('[data-role=macro-run]')
  const prompts=[]
  const start=Date.now()
  for(;;){
    assert.equal(fixture.exitCode,null,'private test window exited')
    const {done,prompt,name,status,failed}=await ui(`({
      done:trace.done,
      failed:!!document.querySelector('[data-role=repair-fail]'),
      name:trace.events.at(-1)?.step.name,
      prompt:document.querySelector('.mc-prompt:has([data-role=macro-once]):not(:has([inert]))')?.textContent,
      status:document.querySelector('[data-role=macro-status]')?.textContent
    })`)
    if(done)break
    assert.ok(Date.now()-start<20000,'timeout: '+item.name+' '+status)
    if(failed){
      assert.ok(expectedError,'unexpected repair panel for '+item.name)
      await click('[data-role=repair-fail]')
      await app.main.wait('trace.done')
      break
    }
    if(!prompt){await sleep(50);continue}
    assert.ok(prompts.length<item.steps.length*2,'too many permission requests')
    if(name!=='list_windows'){
      assert.ok(item.steps.some(step=>step.rawName===name),name)
      assert.ok(prompt.includes(title),'missing private window title in '+name+' permission')
    }
    prompts.push(name)
    await beforeApproval?.(name)
    await click(item===denied&&name==='invoke_control'?'[data-role=macro-deny]':'[data-role=macro-once]')
  }
  const trace=await ui('trace')
  assert.ok(!JSON.stringify(trace).includes(secret),'password appeared in macro events')
  assert.equal(trace.done.cancelled,false)
  if(item===denied){
    assert.ok(prompts.includes('invoke_control'))
    assert.ok(trace.events.some(({step})=>step.name==='invoke_control'&&step.state==='denied'))
    assert.ok(trace.done.error)
  }else if(expectedError)assert.match(trace.done.error,expectedError)
  else assert.equal(trace.done.error,null,item.name+' '+trace.done.error)
  if(item===actions)assert.deepEqual(prompts,['list_windows','set_control_value','list_windows','invoke_control'])
  return trace.events.filter(({step})=>step.state==='success'&&step.name!=='list_windows').map(e=>JSON.parse(e.result))
}

async function duplicateDuringApproval(){
  let other
  const received=[]
  try {
    await run(ambiguous,/未唯一匹配/,async name=>{
      if(name!=='invoke_control')return
      assert.ok(!other)
      other=spawn(path.join(temp,'UiaReceiver.exe'),[title,secret],{stdio:['ignore','pipe','inherit']})
      createInterface({input:other.stdout}).on('line',line=>received.push(line))
      await until('duplicate window',()=>received.length||other.exitCode!==null)
      assert.equal(received[0],'READY')
    })
    assert.deepEqual(received,['READY'])
    assert.deepEqual(signals,[])
    console.log('PASS new duplicate during approval prevents the control action on both windows')
  } finally {
    if(other&&other.exitCode===null){
      const closed=once(other,'close')
      other.kill()
      await closed
    }
  }
}

async function repair(){
  const base='http://127.0.0.1:'+model.address().port+'/v1'
  await ui(`import('./protocol.js').then(({request})=>request('ai.configure',{base:'${base}',model:'test',key:''}))`)
  const role=name=>'[data-role='+name+']'
  const fix=async name=>{
    await click(role('repair-'+name))
    if(name!=='retry'&&name!=='apply')return
    // A failed write can require a separate review before any tool approval.
    const effect=await ui('trace.faults.at(-1).effect')
    if(effect==='applied'||effect==='unknown'){
      assert.ok(await ui('!!document.querySelector("#action[open] [data-role=repair-confirm]")'))
      await click(role('repair-confirm'))
    }
  }
  const saved=async()=>JSON.parse(await readFile(path.join(home,'macros','library.json'),'utf8')).items.find(m=>m.id===broken.id).steps[1]
  const advance=async expression=>{
    for(let i=0;i<12;i++){
      const state=await app.main.wait('('+expression+')?"done":document.querySelector(".mc-prompt .mc-consent:not([inert]) [data-role=macro-once]")?"approve":false')
      if(state==='done')return
      await click(role('macro-once'))
    }
    assert.fail('unexpected approvals')
  }
  await ui('document.querySelector("[data-role=tool-manage]").click();true')
  await ui('document.querySelector("details[data-role=plugins]").open=true')
  await click('button[data-plugin=probe][data-role=plugin-enable]')
  await app.main.wait('document.querySelector("button[data-plugin=probe][data-role=plugin-disable]")')
  await ui('document.querySelector("#tool-menu").hidePopover();true')
  await click('[data-macro-id="'+broken.id+'"]')
  await ui('window.trace={events:[],faults:[],runs:[]};true')
  await ui(`import('./protocol.js').then(({runtimeEvents})=>{
    runtimeEvents.addEventListener('macro.repair',({detail})=>trace.faults.push(detail))
    runtimeEvents.addEventListener('macro.done',({detail})=>trace.runs.push(detail))
  })`)
  await click(role('macro-run'))
  await advance('trace.faults.length===1')
  assert.ok(await ui('document.querySelector("[data-action=invoke_control] [data-role=repair-edit]")'))
  await fix('retry')
  await advance('trace.faults.length===2')
  const runId=await ui('trace.faults[0].id')
  assert.equal(await ui('trace.faults[1].id'),runId)
  await fix('edit')
  await setValue(app.main,'.mc-repair '+role('target-control'),'Modified')
  await fix('reset')
  assert.equal(await ui('document.querySelector(".mc-repair [data-role=target-control]").value'),'Old Apply')
  // A second miss must open the new locator. Undo after a successful fix
  // restores the original tool, not the intermediate unsuccessful target.
  await setValue(app.main,'.mc-repair '+role('target-control'),'Still missing')
  await fix('apply')
  await advance('trace.faults.length===3')
  await fix('edit')
  assert.equal(await ui('document.querySelector(".mc-repair [data-role=target-control]").value'),'Still missing')
  await fix('ai')
  await fix('controls')
  await advance('document.querySelector(".mr-analysis pre")?.textContent.includes("secondButton")')
  assert.equal(requests.length,0)
  const provider='document.querySelector("[data-role=repair-provider]")'
  await ui(provider+'.selectedIndex=1;'+provider+'.dispatchEvent(new Event("change"));true')
  await fix('send')
  await app.main.wait('document.querySelector(".mr-suggestion")?.textContent.includes("插件建议")')
  assert.equal(requests.length,0)
  await setValue(app.main,role('repair-provider'),'ai','change')
  await fix('capture')
  await app.main.wait('document.querySelector(".mr-analysis img")?.naturalWidth>0')
  assert.equal(requests.length,0)
  await fix('send')
  await app.main.wait('document.querySelector(".mr-suggestion")?.textContent.includes("目标分组")')
  assert.equal(requests.length,1)
  const [context,image]=requests[0].messages.at(-1).content
  const records=await ui(`import('./protocol.js').then(({request})=>request('journal.list',{trace:'${runId}',macroId:'${broken.id}'})).then(log=>log.items)`)
  assert.ok(records.some(r=>r.source==='ai'&&r.detail?.operation==='repair'&&r.detail.provider==='model'))
  assert.ok(records.some(r=>r.source==='mcp'&&r.detail?.name==='invoke_control'))
  assert.doesNotMatch(JSON.stringify(records),/Still missing|data:image|Old Apply|private-note-81539/)
  assert.match(image.image_url.url,/^data:image\/png;base64,/)
  assert.ok(!context.text.includes(secret)&&!context.text.includes('before')&&!context.text.includes('private-note-81539'))
  await fix('accept')
  await click('.mc-repair '+role('target-test'))
  await advance('document.querySelector(".mc-repair [data-role=target-result]")?.textContent.includes("未点击")')
  assert.equal((await saved()).locators[0].args.name,'Still missing')
  const signal=text=>'TEXT '+Buffer.from(text).toString('base64')
  assert.deepEqual(signals,[signal('before')])
  if(process.env.RMT_UIA_SHOTS==='1'){
    const {result}=await app.main.send('Page.captureScreenshot',{format:'png'})
    await writeFile(path.join(root,'target','repair.png'),Buffer.from(result.data,'base64'))
  }
  await fix('apply')
  await advance('trace.runs.some(r=>r.id==="'+runId+'")')
  assert.equal(await ui('trace.runs.find(r=>r.id==="'+runId+'").error'),null)
  await until('write after repair',()=>signals.length>=3)
  assert.deepEqual(signals,[signal('before'),'CLICK second',signal('after')])
  assert.equal(await ui('trace.events.filter(e=>e.nodeId==="'+broken.steps[0].id+'"&&e.step.name==="set_control_value"&&e.step.state==="success").length'),1)
  await until('persisted repair',async()=>(await saved()).locators?.[0].args.automation_id==='secondButton')
  assert.equal((await saved()).note,'private-note-81539')
  await ui('document.querySelector("[data-macro-id=\\"'+broken.id+'\\"]").parentElement.querySelector("[data-role=macro-menu]").click();true')
  await click(role('macro-undo-repair'))
  await until('undo repair',async()=>(await saved()).args?.name==='Old Apply')
  assert.deepEqual(await saved(),broken.steps[1])
  await click(role('macro-undo'))
  await until('restore accepted repair',async()=>(await saved()).locators?.[0].args.automation_id==='secondButton')
  await click(role('macro-redo'))
  await until('redo manual rollback',async()=>(await saved()).args?.name==='Old Apply')
  assert.deepEqual(signals,[signal('before'),'CLICK second',signal('after')])
  console.log('PASS retry in place, local plugin, optional screenshot + control suggestions, read-only preview, apply, continue and undo')
  signals.length=0
  await click('[data-macro-id="'+parent.id+'"]')
  await click(role('macro-debug'))
  await click(role('macro-debug-continue'))
  await advance('trace.faults.length===4')
  const nested=await ui('trace.faults.at(-1)')
  assert.equal(nested.stack.at(-1).macroId,child.id)
  assert.ok(await ui('document.querySelector("[data-kind=call] .mc-repair")?.textContent.includes("子宏中的定位")'))
  await fix('edit')
  await click('.mc-repair '+role('target-pick-control'))
  await advance('document.querySelector("[data-role=macro-control-option][data-automation-id=secondButton]")')
  await click('[data-role=macro-control-option][data-automation-id=secondButton]')
  await app.main.wait('document.querySelector(".mc-repair [data-role=target-control]")?.value==="Apply"')
  await fix('apply')
  await advance('trace.runs.some(r=>r.id==="'+nested.id+'")')
  assert.equal(await ui('trace.runs.find(r=>r.id==="'+nested.id+'").error'),null)
  await until('only the synchronous child changed',async()=>{
    const {items}=JSON.parse(await readFile(path.join(home,'macros','library.json'),'utf8'))
    assert.deepEqual(items.find(i=>i.id===parent.id),parent)
    return items.find(i=>i.id===child.id).steps[0].locators[0].args.automation_id==='secondButton'
  })
  await until('child invocation',()=>signals.length===1)
  assert.deepEqual(signals,['CLICK second'])
  assert.equal(requests.length,1)
  console.log('PASS debugging a synchronous child, picking a control manually, and saving to the correct macro despite equal step IDs')
}

async function searchEditor(){
  await click('[data-macro-id="'+target.id+'"]')
  await click('[data-macro-tool=target]')
  const field=key=>'[data-role=target-search] [data-param="'+key+'"]'
  const put=(key,value)=>setValue(app.main,field(key),String(value))
  const set=(key,value)=>setValue(app.main,'[data-role=target-'+key+']',value)
  const saved=async()=>{
    const {items}=JSON.parse(await readFile(path.join(home,'macros','library.json'),'utf8'))
    return items.find(m=>m.id===target.id).steps[0]?.locators[0]
  }
  await click('[data-role=target-search] summary')
  for(const key of ['path','desktop','window_id','max_results','points']){
    assert.equal(await ui('!!document.querySelector('+JSON.stringify(field(key))+')'),false)
  }
  await set('text','^OK$')
  const region={x:0,y:3,width:420,height:110}
  for(const [key,value] of Object.entries(region))await put(key,value)
  await put('language','en-US')
  await put('regex',true)
  await put('case_sensitive',true)
  await until('stored OCR options',async()=>(await saved())?.args.case_sensitive===true)
  assert.deepEqual((await saved()).args,{text:'^OK$',region,language:'en-US',regex:true,case_sensitive:true})
  await set('type','image')
  await set('image',template)
  await click('[data-role=target-search] summary')
  await put('tolerance',12)
  await put('grayscale',true)
  await put('similarity','0.92')
  await until('stored template options',async()=>(await saved())?.args.similarity===0.92)
  assert.deepEqual((await saved()).args,{template_path:template,tolerance:12,grayscale:true,similarity:0.92})
  await put('scales','[0.75,1,1.25]')
  await until('stored multi-scale template',async()=>(await saved())?.args.scales?.length===3)
  assert.deepEqual((await saved()).args.scales,[0.75,1,1.25])
  await set('type','color')
  await set('color','#2244aa')
  await click('[data-role=target-search] summary')
  await put('tolerance','1e')
  await until('incomplete color option',async()=>(await saved())?.drafts?.tolerance==='1e')
  await put('tolerance',6)
  await until('stored color option',async()=>(await saved())?.args.tolerance===6)
  assert.deepEqual(await saved(),{type:'color',args:{color:'#2244aa',tolerance:6}})
  console.log('PASS scoped visual options, OCR region, color tolerance, template matching and drafts')
}

async function locate(){
  await searchEditor()
  const role=key=>'[data-role=target-'+key+']'
  const set=(key,value)=>setValue(app.main,role(key),value)
  const result='document.querySelector("[data-role=target-result]").textContent'
  const test=async names=>{
    await ui('window.trace={events:[]};true')
    await click(role('test'))
    for(const [index,name] of names.entries()){
      await app.main.wait('trace.done||trace.events.filter(e=>e.step.state==="approval").length>'+index+'||!document.querySelector("[data-role=target-test]").disabled')
      assert.equal(await ui('trace.events.at(-1)?.step.name'),name,await ui(result))
      await click('[data-role=macro-once]')
    }
    await app.main.wait('!document.querySelector("[data-role=target-test]").disabled')
    return ui(result)
  }
  await set('type','relative')
  await set('x','50')
  await set('y','50')
  assert.match(await test([]),/已定位.*相对坐标.*未点击/)
  if(process.env.RMT_TARGET_DESKTOP==='1'){
    await set('type','image')
    await set('image',template)
    await sleep(250)
    const image=await test(['find_image'])
    assert.match(image,/已定位.*图片.*未点击/)
    await sleep(1300)
    await set('type','color')
    await set('color','#AF0673')
    const color=await test(['find_color_pattern'])
    assert.equal(color.replace('颜色','图片'),image)
    console.log('PASS desktop screenshot matched the template and the single-pixel color at the same point')
    await sleep(1300)
    await set('type','text')
    await set('text','67235948')
    const ocr=await test(['find_text'])
    assert.match(ocr,/已定位.*文字.*未点击/)
    const [,x,y]=ocr.match(/\((\d+), (\d+)\)/)
    assert.ok(x>125&&x<430&&y>120&&y<208,ocr)
    console.log('PASS desktop OCR highlighted the test label without clicking')
  }
  await set('scope','window')
  await set('window',title)
  await set('type','control')
  await set('control','Apply')
  assert.match(await test(['list_windows','find_control']),/多个控件/)
  await set('control','Missing')
  await click(role('add'))
  const second='.mt-locator + .mt-locator '
  await setValue(app.main,second+role('type'),'control')
  await click(second+role('pick-control'))
  for(let i=0;i<2;i++)await click('[data-role=macro-once]')
  await click('[data-role=macro-control-option][data-automation-id=secondButton]')
  await app.main.wait('document.querySelectorAll("[data-role=target-control]")[1]?.value==="Apply"')
  await click(second+role('up'))
  assert.equal(await ui('document.querySelector("[data-role=target-control]").value'),'Apply')
  await click(role('down'))
  const message=await test(['list_windows','find_control','find_control'])
  assert.match(message,/已定位.*备用 1.*控件.*未点击/)
  assert.deepEqual(signals,[])
  if(process.env.RMT_UIA_SHOTS==='1'){
    const {result}=await app.main.send('Page.captureScreenshot',{format:'png'})
    await writeFile(path.join(root,'target','target-editor.png'),Buffer.from(result.data,'base64'))
  }
  await until('saved locator order',async()=>{
    const {items}=JSON.parse(await readFile(path.join(home,'macros','library.json'),'utf8'))
    const methods=items.find(m=>m.id===target.id).steps[0]?.locators
    return methods?.[0]?.args.name==='Missing'&&methods[1]?.args.automation_id==='secondButton'
  })
  await ui('window.trace={events:[]};true')
  await click('[data-role=macro-run]')
  for(const [index,name] of ['list_windows','find_control','find_control','invoke_control'].entries()){
    await app.main.wait('trace.done||trace.events.filter(e=>e.step.state==="approval").length>'+index)
    assert.equal(await ui('trace.events.at(-1)?.step.name'),name,JSON.stringify(await ui('trace.events.map(e=>[e.step.name,e.step.state])')))
    await click('[data-role=macro-once]')
  }
  await app.main.wait('trace.done?.error===null')
  await until('single fallback click',()=>signals.length)
  assert.deepEqual(signals.splice(0),['CLICK second'])
  console.log('PASS desktop relative preview, ambiguous stop, ordered control fallback, read-only test and exactly one invocation')
}

async function suite(){
  assert.equal((await getTargets(port)).length,0,'test port occupied')
  await mkdir(path.join(home,'macros'),{recursive:true})
  await writeFile(path.join(home,'macros','library.json'),JSON.stringify({
    version:1,items:[inspect,denied,ambiguous,actions,target,broken,child,parent,...failures.map(([item])=>item)]
  }))
  if(process.env.RMT_TARGET_EDITOR_ONLY==='1'){
    app=await launch({home,port})
    return searchEditor()
  }
  await new Promise(resolve=>model.listen(0,'127.0.0.1',resolve))
  const plugin=path.join(home,'plugins','probe'),schema='https://agent-plugins.org/schemas/1.1.0/'
  await mkdir(plugin,{recursive:true})
  await copyFile(path.join(root,'conformance','fixtures','record.mjs'),path.join(plugin,'record.mjs'))
  await writeFile(path.join(plugin,'plugin.json'),JSON.stringify({
    $schema:schema+'plugin.schema.json',name:'probe',version:'1.0.0',
    extensions:{'local.rmt.workbench':{tools:{'worker/review':{macro:true,repair:{mode:'suggest'}}}}}
  }))
  await writeFile(path.join(plugin,'mcp.json'),JSON.stringify({
    $schema:schema+'mcp.schema.json',mcpServers:{worker:{type:'stdio',command:'node',args:['record.mjs']}}
  }))
  await receiver()
  app=await launch({home,port})
  await ui(`import('./protocol.js').then(({runtimeEvents})=>{
    runtimeEvents.addEventListener('macro.step',({detail})=>trace.events.push(detail))
    runtimeEvents.addEventListener('macro.done',({detail})=>{trace.done=detail})
  })`)
  const [hit,mismatch,password]=await run(inspect)
  assert.equal(hit.found,true)
  assert.equal(hit.automation_id,'secondButton')
  assert.equal(hit.parent_id,'second')
  assert.equal(hit.parent_name,'Destination')
  assert.deepEqual(mismatch,{found:false})
  assert.deepEqual(password,{found:false})
  console.log('PASS UIA control tree, parent scope, mismatched parents and password exclusion')
  await duplicateDuringApproval()
  await picker()
  if(process.env.RMT_UIA_PICKER_ONLY==='1')return
  await run(denied)
  for(const [item,error] of failures)await run(item,error)
  assert.deepEqual(signals,[])
  console.log('PASS rejected permission, ambiguous, missing, disabled and password targets')
  await locate()
  const [edit,invoke]=await run(actions)
  assert.equal(edit.updated,true)
  assert.equal(invoke.invoked,true)
  await until('WPF edit and invocation',()=>signals.includes('CLICK second'))
  assert.deepEqual(signals,['TEXT '+Buffer.from(text).toString('base64'),'CLICK second'])
  console.log('PASS real WPF Unicode edit and scoped button click')
  signals.length=0
  try{await repair()}catch(error){
    console.error(await ui('[document.querySelector(".mc-repair")?.innerText,document.querySelector("[data-role=macro-status]").innerText,trace.events.slice(-5).map(e=>[e.step.name,e.step.state])]'))
    throw error
  }
}
try{await suite()}finally{
  if(model.listening)model.close()
  if(fixture&&fixture.exitCode===null)fixture.kill()
  try{await app?.close()}finally{
    assert.equal(path.dirname(temp),path.resolve(os.tmpdir()))
    assert.ok(path.basename(temp).startsWith('rmt-uia-'))
    await rm(temp,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
