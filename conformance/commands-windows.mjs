// Run with --baseline on the original build to reproduce both issue 05 leaks.
import assert from 'node:assert/strict'
import {once} from 'node:events'
import {mkdir,mkdtemp,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:http'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,reviewShot,setValue,sleep} from './windows.mjs'

const baseline=process.argv.includes('--baseline')
const port=9496
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-commands-'))
let app
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
const role=name=>'[data-role="'+name+'"]'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const focused=name=>'document.activeElement === '+el(role(name))
const cards='document.querySelectorAll(".mc-card").length'
const ready=el(role('macro-run'))+'.matches(":enabled:not([hidden])")'
const running=el(role('macro-run-pause'))+'.matches(":enabled:not([hidden])")'
async function click(selector){
  const target=el(selector)
  await wait(target+'?.getClientRects().length && !'+target+'.disabled && !'+target+'.closest("[inert]")')
  await ui(target+'.click();true')
}
async function editor(){
  await ui(el(role('macro-expand'))+'.focus()')
  await wait(focused('macro-expand'))
}
async function key(key,{ctrl=false,shift=false,repeat=false,ime=false}={}){
  const code=key.length===1?'Key'+key.toUpperCase():key
  const windowsVirtualKeyCode=({Enter:13,Escape:27})[key]??key.toUpperCase().charCodeAt(0)
  if(ime){
    // CDP dispatchKeyEvent has no isComposing flag. Exercise the DOM path explicitly.
    const init={key,code,ctrlKey:ctrl,isComposing:true,keyCode:229,bubbles:true,cancelable:true}
    await ui('document.activeElement.dispatchEvent(new KeyboardEvent("keydown",'+JSON.stringify(init)+'))')
    return
  }
  for(const type of ['rawKeyDown','keyUp']){
    const response=await app.main.send('Input.dispatchKeyEvent',{
      type,key,code,windowsVirtualKeyCode,modifiers:(ctrl?2:0)|(shift?8:0),autoRepeat:type==='rawKeyDown'&&repeat
    })
    assert.equal(response.error,undefined)
  }
}

// Count actual host requests even when a numeric macro finishes between frames.
const snapshot=()=>ui('['+cards+',window.commandCounts.run,window.commandCounts.stop]')
async function check(label,action,expected=[0,0,0],known=false){
  const before=await snapshot()
  await action()
  if(expected[1])await wait('window.commandCounts.run > '+before[1])
  if(expected[0])await wait(cards+' > '+before[0])
  await sleep(450)
  const delta=(await snapshot()).map((n,i)=>n-before[i])
  assert.deepEqual(delta,expected,label+' [added steps, starts, stops]')
  console.log(known?'KNOWN':'PASS',label,{steps:delta[0],starts:delta[1],stops:delta[2]})
}
const enter=()=>key('Enter',{ctrl:true})
const escape=()=>key('Escape')
async function search(){
  await key('k',{ctrl:true})
  await wait(focused('search'))
}
async function exercise(){
  await click('[data-macro-id="demo"]')
  await wait(ready+' && '+cards+'===1')
  await search()
  await check('Ctrl+K search Ctrl+Enter',enter,baseline?[0,1,0]:[0,0,0],baseline)
  if(baseline)await wait(el(role('macro-status'))+'.dataset.state==="success"')
  await reviewShot(app,'05-chat-search')
  await click(role('macro-add'))
  await setValue(app.main,role('macro-search'),'结束宏')
  await wait(focused('macro-search')+' && document.querySelector(".ms-action:enabled")?.dataset.macroTool==="return"')
  await check('action search Ctrl+Enter',enter,baseline?[1,1,0]:[0,0,0],baseline)
  if(baseline){
    await wait(el(role('macro-status'))+'.dataset.state==="success"')
    await reviewShot(app,'05-action-search')
    return
  }
  await wait(focused('macro-search'))
  await check('action search composing Enter',()=>key('Enter',{ime:true}))
  await check('action search repeated Enter',()=>key('Enter',{repeat:true}))
  await wait(focused('macro-search'))
  await check('action search Enter',()=>key('Enter'),[1,0,0])
  await reviewShot(app,'05-action-search')
  await wait(el(role('macro-save'))+'.textContent.includes("已保存")')
  await click(role('step-note'))
  await wait(focused('note-text'))
  await setValue(app.main,role('note-text'),'只保存这条备注')
  await check('note Ctrl+Enter saves without running',enter)
  await wait(el(role('step-note-view'))+'?.textContent==="只保存这条备注"')
  await wait(el(role('macro-save'))+'.textContent.includes("已保存")')
  await click('[data-macro-id="waiting"]')
  await wait('document.querySelector(".mc-card[data-node-id=gate]") && '+ready)
  await editor()
  await check('editor composing Ctrl+Enter',()=>key('Enter',{ctrl:true,ime:true}))
  await check('editor repeated Ctrl+Enter',()=>key('Enter',{ctrl:true,repeat:true}))
  await wait(focused('macro-expand'))
  await check('editor Ctrl+Enter',enter,[0,1,0])
  await wait(running)
  await search()
  await setValue(app.main,role('search'),'按键测试')
  await wait(focused('search'))
  await check('Ctrl+K search Esc during run',escape)
  assert.ok(await ui(running))
  await ui(el(role('macro-run-pause'))+'.focus()')
  await wait(focused('macro-run-pause'))
  await ui('window.beforeJournal=document.activeElement;true')
  await check('editor Ctrl+J',()=>key('j',{ctrl:true}))
  await wait('!document.querySelector("#journal").hidden && '+focused('journal-search'))
  await reviewShot(app,'05-journal')
  await check('journal Ctrl+Enter during run',enter)
  await check('journal Esc during run',escape)
  await wait('document.querySelector("#journal").hidden && document.activeElement===window.beforeJournal')
  await check('holding Esc after focus restoration',()=>key('Escape',{repeat:true}))
  assert.ok(await ui(running))
  await check('editor Esc stops exactly once',escape,[0,0,1])
  await wait(ready)
  assert.deepEqual(await snapshot(),[1,1,1],'one explicit start and stop across the entire session')
}

async function chat(){
  // Leave the first request pending until the composer explicitly stops it.
  const requests=[]
  const server=createServer(async req=>{
    const chunks=[]
    for await(const chunk of req)chunks.push(chunk)
    requests.push(JSON.parse(Buffer.concat(chunks)))
  })
  try{
    server.listen(0,'127.0.0.1')
    await once(server,'listening')
    await key('n',{ctrl:true})
    await wait(focused('composer'))
    await click(role('settings'))
    await setValue(app.main,role('base'),'http://127.0.0.1:'+server.address().port+'/v1')
    await setValue(app.main,role('model'),'keyboard-fixture')
    await click(role('save-settings'))
    await wait(focused('composer'))
    await setValue(app.main,role('composer'),'草稿')
    await key('Enter',{ime:true})
    await key('Enter',{repeat:true})
    await key('Enter',{shift:true})
    await sleep(250)
    assert.equal(requests.length,0)
    assert.equal(await ui(el(role('composer'))+'.value.trim()'),'草稿')
    await key('Enter')
    await wait('!'+el(role('stop'))+'.hidden')
    await search()
    await escape()
    await wait(focused('composer'))
    await sleep(400)
    assert.equal(await ui(el(role('stop'))+'.hidden'),false)
    assert.equal(requests.length,1)
    assert.equal(requests[0].messages.at(-1).content,'草稿')
    await escape()
    await wait(el(role('stop'))+'.hidden')
    assert.deepEqual(await snapshot(),[1,1,1])
    console.log('PASS composer sends once, search Esc preserves generation, composer Esc stops')
  }finally{
    server.closeAllConnections()
    server.close()
  }
}

try{
  assert.equal((await getTargets(port)).length,0,'test port occupied')
  const items=[
    {kind:'macro',id:'demo',name:'按键测试',steps:[{id:'ret',kind:'return',value:27}]},
    {kind:'macro',id:'waiting',name:'按键等待',steps:[
      {kind:'variable',id:'gate',scope:'shared',name:'放行',op:'wait',value:true,timeoutMs:120000}
    ]}
  ]
  await mkdir(path.join(home,'macros'))
  await writeFile(path.join(home,'macros','library.json'),JSON.stringify({version:1,items}))
  app=await launch({home,port})
  await ui(`(()=>{
    // rmtPost is read-only. Observe protocol.js serializing outbound envelopes.
    const stringify=JSON.stringify
    const counts=window.commandCounts={run:0,stop:0}
    JSON.stringify=function(value,...args){
      const message=stringify(value,...args)
      if(value?.epoch && Number.isInteger(value.id)){
        const {method}=value
        if(method==='macro.run')counts.run++
        if(method==='macro.stop'||method==='macro.stopAll')counts.stop++
      }
      return message
    }
  })()`)
  await exercise()
  if(!baseline)await chat()
}catch(error){
  if(app)await reviewShot(app,'05-failure').catch(()=>{})
  throw error
}finally{
  await app?.close()
  await rm(home,{recursive:true,force:true,maxRetries:6,retryDelay:200})
}
