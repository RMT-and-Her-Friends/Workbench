// An independent writer competes with the real editor. No macros are run.
import {createMacroStore,macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {mkdir,mkdtemp,readFile,readdir,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:net'
import path from 'node:path'
import os from 'node:os'
import {launch} from '../helpers/windows.mjs'

const socket=createServer()
await new Promise((resolve,reject)=>socket.once('error',reject).listen(0,'127.0.0.1',resolve))
const {port}=socket.address()
await new Promise(resolve=>socket.close(resolve))
const temp=path.resolve(os.tmpdir())
const home=await mkdtemp(path.join(temp,'rmt-recovery-'))
const file=path.join(createMacroStore(home),'library.json')
const disk=()=>readFile(macroFile(home,'library.json'),'utf8')
const macro=(id,name)=>({kind:'macro',id,name,steps:[]})
const base={version:1,items:[macro('m','本地内容')]}
const competing={version:1,items:[macro('m','外部修改'),macro('extra','外部新增')]}
const bytes=JSON.stringify(competing,null,2)
const role=name=>'[data-role="macro-'+name+'"]'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
let app,page
const ui=expr=>page.eval(expr)
const wait=expr=>page.wait(expr)
async function click(selector){
  const b=el(selector)
  await wait(b+'?.getClientRects().length && !'+b+'.disabled && !'+b+'.closest("[inert]")')
  await ui(b+'.click();true')
}
const saved=()=>wait(el(role('save'))+'.textContent.includes("已保存")')
const conflict=()=>wait(el(role('save'))+'.textContent.includes("处理冲突")')
try{
  await mkdir(path.dirname(file))
  await writeFile(file,JSON.stringify(base))
  app=await launch({home,port})
  page=await app.main.workspace('rmt-macro')
  await click('[data-macro-id="m"]')
  await writeFile(macroFile(home,'library.json'),bytes)
  await click(role('new'))
  await conflict()
  await click(role('new'))
  await click(role('save'))
  const draft=JSON.parse(await ui(el('#macro-pop textarea')+'.value'))
  assert.equal(draft.items.length,3)
  assert.deepEqual(draft.items[0],base.items[0])
  await click(role('retry-original'))
  await wait(el('#macro-pop .ma-warning')+'.textContent.includes("仍与原版不同")')
  assert.equal(await disk(),bytes)
  await click(role('reload'))
  await saved()
  await wait(el('[data-macro-id="extra"]')+'?.getClientRects().length')
  assert.equal(await disk(),bytes)
  const versions=macroFile(home,'versions')
  const backups=(await readdir(versions)).filter(name=>name.includes('-draft-'))
  assert.equal(backups.length,1)
  assert.deepEqual(JSON.parse(await readFile(path.join(versions,backups[0]),'utf8')),draft)
  await click(role('versions'))
  await click(role('version')+'[data-reason=draft]')
  await click(role('recover-item')+'[data-item="'+draft.items[1].id+'"]')
  await click(role('restore-ok'))
  await wait(el('[data-macro-id="'+draft.items[1].id+'"]')+'?.getClientRects().length')
  await saved()
  const restored=JSON.parse(await disk())
  assert.deepEqual(restored.items,[...competing.items,draft.items[1]])
  await click(role('new'))
  await saved()
  const before=await disk()
  assert.deepEqual(JSON.parse(before).items.slice(0,3),restored.items)
  assert.equal(JSON.parse(before).items.length,4)
  console.log('PASS external revision remains byte-identical, full draft recovery and subsequent edits')

  await writeFile(macroFile(home,'library.json'),bytes)
  await click(role('new'))
  await conflict()
  await writeFile(macroFile(home,'library.json'),before)
  await click(role('save'))
  await click(role('retry-original'))
  await saved()
  assert.equal(JSON.parse(await disk()).items.length,5)
  console.log('PASS retry succeeds only after the original revision is restored')

  // Drop the response *after* the native service has committed. Simulate a
  // subsequent connection without the in-memory receipt. Access only the
  // disposable shell's transport, with no test hooks in the editor or service.
  await app.main.eval(`(()=>{
    const receive=window.rmtReceive
    window.fault={writes:0,checks:0}
    window.rmtReceive=m=>{
      const value=m.value
      if(value?.revision&&value.triggers&&!value.library){
        window.fault.writes++
        return receive({...m,error:{code:'disconnected'}})
      }
      if(value?.state==='committed'&&value.value?.revision){
        window.fault.checks++
        return receive({...m,value:{state:'unknown'}})
      }
      return receive(m)
    }
    window.restoreReplies=()=>{window.rmtReceive=receive}
    return true
  })()`)
  await click(role('new'))
  const uncertain=()=>wait(el(role('save'))+'.textContent.includes("核对保存") && !'+el(role('save'))+'.disabled')
  await uncertain()
  const committed=await disk()
  assert.equal(JSON.parse(committed).items.length,6)
  for(const name of ['rmt-macro-service','rmt-macro']){
    const veto=await app.main.eval(`Promise.all([import('./protocol.js'),import('./plugin-runtime.js')]).then(async ([{request},{changePlugin}])=>{
      const name=${JSON.stringify(name)}
      const current=async()=>(await request('tools.catalog')).plugins.find(p=>p.name===name)
      const {stamp}=await current()
      const error=await changePlugin({name,stamp,enabled:false}).then(()=>'',e=>e.detail||e.message)
      return {error,enabled:(await current()).enabled}
    })`)
    assert.equal(veto.enabled,true)
    assert.match(veto.error,/保存|核对/)
    await uncertain()
  }
  await click(role('save'))
  await wait(el(role('reload'))+'?.getClientRects().length')
  assert.equal(await ui('!!'+el(role('retry-original'))),false)
  const local=JSON.parse(await ui(el('#macro-pop textarea')+'.value'))
  assert.equal(local.items.length,6)
  const fault=await app.main.eval('window.restoreReplies();window.fault')
  assert.equal(fault.writes,1)
  assert.ok(fault.checks>=2)
  await click(role('reload'))
  await saved()
  assert.equal(await disk(),committed)
  const next=(await readdir(versions)).filter(name=>name.includes('-draft-')&&!backups.includes(name))
  assert.equal(next.length,1)
  assert.deepEqual(JSON.parse(await readFile(path.join(versions,next[0]),'utf8')),local)
  await click(role('new'))
  await saved()
  assert.equal(JSON.parse(await disk()).items.length,7)
  console.log('PASS uncertain writes veto provider and workspace disable, back up before reload and never replay')
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),temp)
    assert.ok(path.basename(home).startsWith('rmt-recovery-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
