// An independent writer competes with the real editor. No macros are run.
import assert from 'node:assert/strict'
import {mkdir,mkdtemp,readFile,readdir,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:net'
import path from 'node:path'
import {launch,root} from './windows.mjs'

const socket=createServer()
await new Promise((resolve,reject)=>socket.once('error',reject).listen(0,'127.0.0.1',resolve))
const {port}=socket.address()
await new Promise(resolve=>socket.close(resolve))
const temp=path.join(root,'target')
const home=await mkdtemp(path.join(temp,'rmt-recovery-'))
const file=path.join(home,'macros','library.json')
const versions=path.join(home,'macros','versions')
const disk=()=>readFile(file,'utf8')
const macro=(id,name)=>({kind:'macro',id,name,steps:[]})
const base={version:1,items:[macro('m','本地内容')]}
const competing={version:1,items:[macro('m','外部修改'),macro('extra','外部新增')]}
const bytes=JSON.stringify(competing,null,2)
const role=name=>'[data-role="macro-'+name+'"]'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
let app
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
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
  await click('[data-macro-id="m"]')
  await writeFile(file,bytes)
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

  await writeFile(file,bytes)
  await click(role('new'))
  await conflict()
  await writeFile(file,before)
  await click(role('save'))
  await click(role('retry-original'))
  await saved()
  assert.equal(JSON.parse(await disk()).items.length,5)
  console.log('PASS retry succeeds only after the original revision is restored')
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),temp)
    assert.ok(path.basename(home).startsWith('rmt-recovery-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
