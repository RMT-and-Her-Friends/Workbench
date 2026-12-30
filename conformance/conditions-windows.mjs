// Real editor, condition controllers and vision MCP in an isolated profile.
// Only generated PNG files and arithmetic. No desktop capture or input.
import {macroFile} from './plugin-data.mjs'
import assert from 'node:assert/strict'
import {mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {policySource,getTargets,launch,replaceTestFrame,setValue,sleep} from './windows.mjs'

const port=9387
const temp=await mkdtemp(path.join(os.tmpdir(),'rmt-conditions-'))
const home=path.join(temp,'profile')
const frame=path.join(temp,'frame.png'),template=path.join(temp,'marker.png')
const role=name=>'[data-role="'+name+'"]'
const param=name=>'[data-param="'+name+'"]'
const branch=key=>'[data-branch="'+key+'"]'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const status=el(role('macro-status'))
let app,hit,miss
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
async function click(selector){
  const target=el(selector)
  await wait(target+'?.getClientRects().length && !'+target+'.disabled && !'+target+'.closest("[inert]")')
  await ui(target+'.click();true')
}
async function fill(selector,value,event='input'){
  await wait('!!'+el(selector))
  assert.equal(await setValue(app.main,selector,value,event),value)
}
const display=image=>replaceTestFrame(frame,image)
async function prepare(){
  assert.equal((await getTargets(port)).length,0,'test port occupied')
  app=await launch({home,port})
  const [red,blue]=await ui(`['#ff0000','#0000ff'].map(color=>{
    const c=document.createElement('canvas'),g=c.getContext('2d')
    c.width=c.height=12;g.fillStyle=color;g.fillRect(0,0,12,12)
    return c.toDataURL().split(',')[1]
  })`)
  hit=red
  miss=blue
  await writeFile(template,hit,'base64')
  await display(miss)
  await click(role('tool-manage'))
  await fill(role('policy-source'),await policySource(app.main),'change')
  const policy=role('tool-policy')+'[data-tool="find_image"]'
  await fill(policy,'approve','change')
  await wait('!'+el(role('tool-refresh'))+'.disabled && '+el(policy)+'.value==="approve"')
  await ui('document.querySelector("#tool-menu").hidePopover();true')
  await ui(`import('./protocol.js').then(({runtimeEvents})=>{
    runtimeEvents.addEventListener('macro.step',({detail:{step,result}})=>{
      if(step.state!=='success')return
      if(step.name==='find_image')sample.probes.push(JSON.parse(result).found)
      if(step.name==='calculate')sample.values.push(JSON.parse(result).value)
    })
  })`)
}
async function add(tool,key){
  await click(key?branch(key)+' > .mc-list > '+role('macro-branch-add'):role('macro-add'))
  await click('[data-macro-tool="'+tool+'"]')
}
async function createFlow(name){
  await click(role('macro-new'))
  await add(name)
  await fill(role('flow-probe'),'find_image','change')
  for(const [key,value] of [['path',frame],['template_path',template]])
    await fill(role('flow-probe-fields')+' '+param(key),value)
}
async function save(){
  const id=await ui(el('[data-macro-id][aria-current=true]')+'.dataset.macroId')
  await ui(el(role('macro-save'))+'.click();true')
  await wait(el(role('macro-save'))+'.textContent.includes("已保存")')
  const {items}=JSON.parse(await readFile(macroFile(home,'library.json'),'utf8'))
  const [flow]=items.find(item=>item.id===id).steps
  assert.equal(flow.itemAs,'检测结果')
  assert.equal(flow.args.when,'matched')
  assert.equal(flow.args.interval_ms,500)
  assert.equal(flow.probe.kind,'tool')
  assert.equal(flow.probe.rawName,'find_image')
  assert.ok(flow.probe.definition)
  assert.equal(flow.probe.args.path,frame)
  assert.equal(flow.probe.args.template_path,template)
  return flow
}
async function run(){
  await ui('window.sample={probes:[],values:[]};true')
  await click(role('macro-run'))
}
async function finish(expected='success'){
  const state=await app.main.wait('["success","error","stopped"].includes('+status+'.dataset.state) && '+status+'.dataset.state',
    {timeout:expected==='stopped'?2500:15000})
  assert.equal(state,expected,await ui(status+'.textContent'))
  return ui('sample')
}
async function waiting(){
  await createFlow('wait_condition')
  await add('if','matched')
  await fill(role('macro-condition-left'),'检测结果.center_x')
  await fill(role('macro-condition-right'),'6')
  await add('calculate','then')
  await fill(branch('then')+' '+param('expression'),'23 * 17')
  await add('calculate','timeout')
  await fill(branch('timeout')+' '+param('expression'),'14 * 17')
  const saved=await save()
  assert.equal(saved.args.timeout_ms,10000)
  await run()
  await wait('sample.probes[0]===false')
  assert.deepEqual(await ui('sample.values'),[])
  await display(hit)
  const matched=await finish()
  assert.equal(matched.probes.at(-1),true)
  assert.deepEqual(matched.values,[391])
  console.log('PASS wait for image, read 检测结果.center_x and run only the matched calculation')

  await display(miss)
  await run()
  await wait('sample.probes[0]===false')
  await click(role('macro-stop'))
  assert.deepEqual((await finish('stopped')).values,[])
  console.log('PASS stop a pending image wait without executing either branch')

  await fill(param('timeout_ms'),'1600')
  const started=performance.now()
  await run()
  const timeout=await finish()
  assert.ok(performance.now()-started>=1600,'timeout branch ran early')
  assert.ok(timeout.probes.length>=2 && timeout.probes.every(found=>found===false))
  assert.deepEqual(timeout.values,[238])
  console.log('PASS repeated misses execute only the timeout calculation')

  await run()
  await wait('sample.probes[0]===false')
  await click(role('macro-run-pause'))
  await wait(status+'.dataset.state==="paused"')
  const ordinaryCount=await ui('sample.probes.length')
  await display(hit)
  await sleep(1800)
  assert.equal(await ui('sample.probes.length'),ordinaryCount)
  await click(role('macro-run-resume'))
  assert.deepEqual((await finish()).values,[391])
  console.log('PASS ordinary pause freezes the condition deadline without enabling debugging')

  await display(miss)
  await ui('window.sample={probes:[],values:[]};true')
  await click(role('macro-debug'))
  await click(role('macro-debug-continue'))
  await wait('sample.probes[0]===false')
  await click(role('macro-debug-pause'))
  await wait(status+'.dataset.state==="paused"')
  const count=await ui('sample.probes.length')
  await display(hit)
  await sleep(1800)
  assert.equal(await ui('sample.probes.length'),count)
  await click(role('macro-debug-step'))
  await wait('document.querySelector("[data-action=if][data-debug-paused=true]")!==null')
  assert.deepEqual(await ui('sample.values'),[])
  await click(role('macro-debug-continue'))
  assert.deepEqual((await finish()).values,[391])
  const log=await ui('document.querySelector(".mc-log").textContent')
  assert.ok(log.includes('条件成立') && log.includes('23 * 17') && log.includes(' ms') && !log.includes('_flow'),log)
  console.log('PASS paused polling excludes debug time, step enters matched branch and shows resolved arguments')

  await display(miss)
  await fill(param('when'),'unmatched','change')
  await fill(role('macro-condition-left'),'检测结果.found')
  await fill(role('macro-condition-right'),'false')
  await run()
  assert.deepEqual(await finish(),{probes:[false],values:[391]})
  console.log('PASS inverted condition matches on the first sample')
}
async function looping(){
  await display(hit)
  await createFlow('while_condition')
  await add('calculate','body')
  await fill(branch('body')+' '+param('expression'),'34 * 13')
  await save()
  await run()
  await wait('sample.values.length>=2')
  await display(miss)
  const {probes,values}=await finish()
  assert.ok(values.every(value=>value===442))
  assert.deepEqual(probes,[...values.map(()=>true),false])
  console.log('PASS one calculation per match, exit normally when image disappears')

  await display(hit)
  await add('if','body')
  await fill(role('macro-condition-left'),'检测结果.found')
  await fill(role('macro-condition-right'),'true')
  await add('break','then')
  await add('return')
  await fill(role('return-value'),'已命中')
  await run()
  assert.deepEqual(await finish(),{probes:[true],values:[442]})
  assert.ok(await ui(status+'.textContent.includes("已命中")'))
  console.log('PASS condition loop breaks on the first match and returns text without another probe')
}

async function combined(){
  await display(hit)
  await click(role('macro-new'))
  await add('find_combination')
  await fill(param('path'),frame)
  const editor='.mf-row-editor '
  async function row(type,key,value){
    await fill(role('row-type'),type)
    await click(role('row-add'))
    if(key)await fill(editor+param(key),value)
    await click(role('row-apply'))
    await wait('!'+el(role('row-apply')))
  }
  await row('image','template_path',template)
  await row('color')
  await row('text','text','示例')
  const values=()=>ui('JSON.parse('+el(param('targets'))+'.value)')
  assert.deepEqual((await values()).map(t=>t.type),['image','color','text'])
  await click('.mf-row:last-child '+role('row-remove'))
  await row('color','points',JSON.stringify([{dx:0,dy:0,color:'#0000FF'}]))
  await fill(param('minimum'),'2')
  await fill(role('macro-variable'),'搜索')
  await add('return')
  await fill(role('return-value'),JSON.stringify(['搜索.found','搜索.count','搜索.targets.0.matches.0.center_x','搜索.targets.1.found','搜索.targets.2.found'].map($var=>({$var}))))
  await ui("import('./protocol.js').then(({runtimeEvents})=>runtimeEvents.addEventListener('macro.done',({detail})=>{window.combo=detail.returnValue}))")
  for(const threshold of [2,3]){
    await fill(param('minimum'),String(threshold))
    await ui('window.combo=null;true')
    await run()
    await wait(el('.mc-prompt pre')+'?.textContent.includes("搜索目标")')
    await click(role('macro-once'))
    await finish()
    assert.deepEqual(JSON.parse(await wait('window.combo')),[threshold===2,2,6,true,false])
  }
  console.log('PASS mixed target editor, count target hits, threshold and coordinate bindings')
}

try{
  await prepare()
  await waiting()
  await looping()
  await combined()
}catch(error){
  if(app)console.error(await ui(`({sample:window.sample,status:${status}?.textContent,
    toast:document.querySelector('.toast')?.textContent,prompt:document.querySelector('.mc-prompt')?.textContent})`).catch(()=>null))
  throw error
}finally{
  try{await app?.close()}finally{
    await rm(temp,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
