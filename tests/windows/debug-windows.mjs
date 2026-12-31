// Real editor, workers and built-in arithmetic only. No AI, input or user data.
import {createMacroStore,macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,root,setValue} from '../helpers/windows.mjs'

const port=9383
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-debug-'))
const library=path.join(createMacroStore(home),'library.json')
const tool=(id,rawName,args)=>({id,kind:'tool',plugin:'rmt-basic',server:'basic',rawName,args})
const calc=(id,expression)=>tool(id,'calculate',{expression})
const macro=(id,name,steps)=>({id,kind:'macro',name,parent:null,steps})
const items=[
  macro('loop','循环调试',[{...calc('seed','23 * 17'),saveAs:'初值'}]),
  macro('other','独立计算',[calc('independent','41 * 13')]),
  macro('pause','暂停调试',[
    {...calc('disabled','99'),disabled:true},
    tool('delay','wait',{milliseconds:1800}),calc('after','47 * 17')
  ])
]
const role=name=>'[data-role="'+name+'"]'
const card=id=>'.mc-card[data-node-id="'+id+'"]'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const status=el(role('macro-status'))
const marked='.mc-card[data-debug-paused=true]'
let app
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
async function click(name,selector=role(name)){
  const target=el(selector)
  await wait(target+'?.getClientRects().length && !'+target+'.disabled && !'+target+'.closest("[inert]")')
  await ui(target+'.click();true')
}
async function select(id){
  const row='[data-macro-id="'+id+'"]'
  await click(id,row)
  await wait(el(row)+'.ariaCurrent==="true"')
}
async function fill(selector,value){
  await wait(el(selector)+'?.getClientRects().length')
  assert.equal(await setValue(app.main,selector,value),value)
}
async function calculations(expected){
  const values=await ui(`[...document.querySelectorAll('.mc-log [data-state=success]')]
    .filter(row=>row.querySelector('span').textContent.endsWith('计算'))
    .map(row=>JSON.parse(row.querySelector('[data-role=macro-result]').textContent).value)`)
  assert.deepEqual(values,expected)
}
async function paused(id,expected){
  await wait(el(card(id)+'[data-debug-paused=true]')+'?.getClientRects().length')
  assert.equal(await ui('document.querySelectorAll("'+marked+'").length'),1)
  await calculations(expected)
}
async function finish(expected='success'){
  const state=await app.main.wait('["success","error","stopped"].includes('+status+'.dataset.state) && '+status+'.dataset.state',
    {timeout:expected==='stopped'?3000:15000})
  assert.equal(state,expected,await ui(status+'.textContent'))
  assert.equal(await ui(el(marked)),null)
}
async function prepare(){
  await mkdir(path.dirname(library))
  await writeFile(library,JSON.stringify({version:1,items}))
  assert.equal((await getTargets(port)).length,0,'test port occupied')
  app=await launch({home,port})
  await select('loop')
  // Add the flow in the editor so it stores the current controller definition.
  await click('macro-add')
  await click('repeat','[data-macro-tool="repeat_count"]')
  await fill('[data-param="count"]','2')
  await click('macro-flow-advanced')
  await fill(role('macro-item-as'),'轮次')
  await click('break on loop','[data-action="repeat_count"] '+role('macro-breakpoint'))
  const body='[data-branch="body"] > .mc-list > '
  for(const [index,expression] of ['14 * 17','12 * 13'].entries()){
    await click('add calculation',body+role('macro-branch-add'))
    const step=body+'.mc-group:nth-child('+(index+1)+') '
    await click('calculate','[data-macro-tool="calculate"]')
    await fill(step+'[data-param="expression"]',expression)
    if(index===1)await click('break in loop',step+role('macro-breakpoint'))
  }
  await ui(el(role('macro-save'))+'.click();true')
  await wait(el(role('macro-save'))+'.textContent.includes("已保存")')
  const book=JSON.parse(await readFile(macroFile(home,'library.json'),'utf8'))
  const loop=book.items.find(item=>item.id==='loop').steps[1]
  assert.equal(loop.breakpoint,true)
  assert.equal(loop.branches.body[1].breakpoint,true)
  await app.close()
  app=undefined
  app=await launch({home,port})
  await select('loop')
  return loop
}
async function debugLoop(loop){
  const [first,second]=loop.branches.body
  await click('macro-run')
  await finish()
  await calculations([391,238,156,238,156])
  console.log('PASS saved breakpoints ignored by ordinary execution')

  await click('macro-debug')
  await paused(loop.id,[391])
  const vars=el(role('macro-debug-vars'))
  if(!await ui(vars+'?.getClientRects().length'))await click('macro-vars-tab')
  await wait(vars+'?.getClientRects().length')
  const initial=await ui(vars+'.innerText')
  assert.ok(initial.includes('初值') && initial.includes('391'),initial)
  for(const name of ['macro-debug-step','macro-debug-continue','macro-stop']){
    assert.ok(await ui(`(() => {
      const button=${el(role(name))},r=button.getBoundingClientRect()
      return button.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2))
    })()`),name+' should be reachable at the default window size')
  }
  await click('macro-debug-step')
  await paused(first.id,[391])
  assert.match(await ui(vars+'.innerText'),/轮次\D*1\b/)
  await click('macro-debug-continue')
  await paused(second.id,[391,238])

  await select('other')
  await click('macro-run')
  await finish()
  await calculations([533])
  await select('loop')
  await paused(second.id,[391,238])
  if(!await ui(vars+'?.getClientRects().length'))await click('macro-vars-tab')
  await click('macro-debug-continue')
  // The next breakpoint has the same node ID. Wait for the next iteration.
  await wait('/轮次\\D*2\\b/.test('+vars+'?.innerText)')
  await paused(second.id,[391,238,156,238])
  const output=path.join(root,'dist','screenshots')
  await mkdir(output,{recursive:true})
  const {result}=await app.main.send('Page.captureScreenshot',{format:'png'})
  await writeFile(path.join(output,'macro-debug-loop.png'),Buffer.from(result.data,'base64'))
  await click('macro-debug-continue')
  await finish()
  assert.ok(!(await ui(vars+'.textContent')).includes('轮次'))
  await calculations([391,238,156,238,156])
  console.log('PASS step into loop, live variables, independent run and repeated breakpoint')
}
async function stopBoth(){
  await select('other')
  await click('macro-debug')
  await paused('independent',[])
  await select('pause')
  await click('macro-debug')
  await paused('delay',[])
  await click('macro-stop-all')
  await finish('stopped')
  await select('other')
  await finish('stopped')
  await calculations([])
  console.log('PASS stopping two paused workers without executing either step')
}
async function manualPause(){
  await select('pause')
  await click('macro-debug')
  await paused('delay',[])
  await click('macro-debug-continue')
  await wait(el(card('delay'))+'.dataset.state==="running"')
  await click('macro-debug-pause')
  await paused('after',[])
  assert.equal(await ui(el(card('delay'))+'.dataset.state'),'success')
  await click('macro-stop')
  await finish('stopped')
  await calculations([])
  console.log('PASS first enabled step, pause after a running wait and stop before calculation')
}
try{
  const loop=await prepare()
  await debugLoop(loop)
  await manualPause()
  await stopBoth()
}catch(error){
  if(app)console.error(await ui(`({status:${status}?.textContent,paused:${el(marked)}?.dataset.nodeId,
    variables:${el(role('macro-debug-vars'))}?.innerText,toast:document.querySelector('.toast')?.textContent})`).catch(()=>null))
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-debug-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
