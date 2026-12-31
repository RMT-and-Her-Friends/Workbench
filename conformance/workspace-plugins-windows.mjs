import assert from 'node:assert/strict'
import {cp,mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {launch,getTargets,setValue} from './windows.mjs'
import {workspaceManagement} from './workspace-management.mjs'
import {verifyPrivateDataRemoval} from './workspace-erasure.mjs'
import {fixtureData} from './plugin-data.mjs'

const home=await mkdtemp(path.join(os.tmpdir(),'rmt-workspaces-')),port=9587
let app,page
const ui=expr=>page.eval(expr)
const wait=expr=>page.wait(expr,{timeout:7000})
const role=name=>'document.querySelector(\'[data-role='+name+']\')'
const click=async name=>{
  const target=role(name)
  await wait(target+'?.getClientRects().length&&!'+target+'.disabled')
  await ui(target+'.click();true')
}
const toggle=(...args)=>workspaceManagement(app).toggle(...args)
const transfer=(...args)=>workspaceManagement(app).transfer(...args)
const check=async(macro)=>{
  page=app.main
  for(const [id,enabled] of [['rmt-macro',macro]]){
    const frame=`document.querySelector('iframe[title="${id}"]')`
    await wait('!!'+frame+'==='+enabled)
    if(enabled)assert.equal(await ui(frame+'.contentDocument===null&&'+frame+'.sandbox.value==="allow-scripts allow-forms"'),true)
  }
  assert.equal(await ui("document.querySelector('[data-role=note],[data-role=macro-new]')===null"),true)
  if(macro)page=await app.main.workspace('rmt-macro')
}
try{
  assert.equal((await getTargets(port)).length,0)
  app=await launch({home,port})
  await check(true)
  await click('home-example')
  await click('macro-run')
  await wait(role('macro-status')+'.dataset.state==="success"')
  console.log('PASS create and run a macro without the chat plugin')
  await toggle('rmt-macro',false)
  await check(false)
  await click('journal-toggle')
  await click('journal-toggle')
  await app.close()
  app=await launch({home,port})
  await check(false)
  console.log('PASS standalone shell, journal, plugin manager and persisted choices')
  await toggle('rmt-macro',true)
  await check(true)
  await wait("!!document.querySelector('[data-macro-id]')")
  await toggle('rmt-macro',false)
  await toggle('rmt-macro',true)
  await check(true)
  await click('macro-launcher')
  await wait("document.querySelectorAll('#macro-launcher').length===1")
  console.log('PASS restored macro library and repeated workspace reload')
  await toggle('rmt-macro',false)
  await app.close()
  // No preinstallation or build-time registration. Only the disposable profile changes.
  const plain=path.join(home,'plugins','plain-editor')
  await mkdir(plain)
  const frontend={api:1,layout:true,permissions:['workspace','storage'],views:['content'],workspace:{title:'笔记'}}
  await writeFile(path.join(plain,'plugin.json'),JSON.stringify({
    $schema:'https://agent-plugins.org/schemas/1.1.0/plugin.schema.json',
    name:'plain-editor',version:'1.0.0',extensions:{'local.rmt.workbench':{frontend}}
  }))
  await writeFile(path.join(plain,'layout.html'),'<template data-view="content"><textarea id="note"></textarea></template>')
  await writeFile(path.join(plain,'main.js'),"export function activate(ctx){document.querySelector('#note').value=ctx.storage.get('note')||ctx.id}")
  const copies=[['rmt-macro','example-editor']]
  for(const [from,name] of copies){
    const dest=path.join(home,'plugins',name)
    await cp(path.join(home,'plugins',from),dest,{recursive:true})
    const file=path.join(dest,'plugin.json'),spec=JSON.parse(await readFile(file,'utf8'))
    spec.name=name
    spec.version='2.0.0'
    await writeFile(file,JSON.stringify(spec))
  }
  app=await launch({home,port})
  const legacy='workbench.plugin.12:plain-editor.storage.note'
  await app.main.eval(`localStorage.setItem('${legacy}',JSON.stringify('历史文稿'));true`)
  await toggle('plain-editor',true)
  page=await app.main.workspace('plain-editor')
  await wait("document.querySelector('#note')?.value==='plain-editor'")
  assert.equal(await ui("document.querySelector('.wordmark,#workbench-side')===null"),true)
  await toggle('plain-editor',false)
  await transfer('plain-editor','browser')
  await toggle('plain-editor',true)
  page=await app.main.workspace('plain-editor')
  await wait("document.querySelector('#note')?.value==='历史文稿'")
  assert.equal(await app.main.eval(`JSON.parse(localStorage.getItem('${legacy}'))`),'历史文稿')
  await toggle('plain-editor',false)
  console.log('PASS browser records remain private until explicit transfer, originals retained')
  if(process.env.RMT_ARCHITECTURE_DESKTOP)await verifyPrivateDataRemoval(app,legacy)
  for(const [,name] of copies){
    await toggle(name,true)
    page=await app.main.workspace(name)
    assert.equal(await ui('typeof window.rmtPost'), 'undefined')
    assert.equal(await ui('(()=>{try{return !!parent.document}catch{return false}})()'),false)
  }
  await wait("!!document.querySelector('[data-macro-id]')")
  await ui("document.querySelector('[data-macro-id]').click();true")
  await click('macro-run')
  await wait(role('macro-status')+'.dataset.state==="success"')
  const notes=path.join(home,'plugins','example-notes')
  await mkdir(notes)
  await writeFile(path.join(notes,'plugin.json'),JSON.stringify({$schema:'https://agent-plugins.org/schemas/1.1.0/plugin.schema.json',name:'example-notes',version:'2.0.0',extensions:{'local.rmt.workbench':{frontend}}}))
  await writeFile(path.join(notes,'layout.html'),'<template data-view="content"><textarea data-role="note"></textarea></template>')
  await writeFile(path.join(notes,'main.js'),"export function activate(ctx){const el=document.querySelector('textarea');el.value=ctx.storage.get('note')||'';el.oninput=()=>ctx.storage.set('note',el.value)}")
  await app.close()
  app=await launch({home,port})
  await toggle('example-notes',true)
  page=await app.main.workspace('example-notes')
  await wait('!!'+role('note'))
  assert.equal(await ui(role('note')+'.value'),'')
  await setValue(page,'[data-role=note]','第三方草稿')
  await toggle('example-notes',false)
  await app.close()
  const original=fixtureData(home,'example-notes','workspace.json')
  const owner=path.basename(path.dirname(original))
  const bytes=await readFile(original,'utf8')
  assert.ok(bytes.includes('第三方草稿'))
  const dir=path.join(home,'plugins','example-notes')
  const manifest=path.join(dir,'plugin.json'),entry=path.join(dir,'main.js')
  const spec=JSON.parse(await readFile(manifest,'utf8'))
  spec.version='2.0.1'
  await writeFile(manifest,JSON.stringify(spec))
  await writeFile(entry,await readFile(entry,'utf8')+"\ndocument.body.dataset.version='2.0.1'\n")
  app=await launch({home,port})
  await toggle('example-notes',true)
  page=await app.main.workspace('example-notes')
  await wait("document.body.dataset.version==='2.0.1'")
  const isolated=async()=>{
    await wait('!!'+role('note'))
    assert.equal(await ui(role('note')+'.value'),'')
    assert.equal(await ui("document.body.innerText.includes('第三方草稿')"),false)
  }
  await isolated()
  await toggle('example-notes',false)
  if(app.denyNextReview){
    await transfer('example-notes',owner,true)
    await toggle('example-notes',true)
    page=await app.main.workspace('example-notes')
    await isolated()
    await toggle('example-notes',false)
    console.log('PASS denied transfer leaves the original draft private after reactivation')
  }
  await transfer('example-notes',owner)
  await toggle('example-notes',true)
  page=await app.main.workspace('example-notes')
  assert.equal(await readFile(original,'utf8'),bytes)
  console.log('PASS changed code gets no drafts by name, approved transfer preserves the old file')
  await wait(role('note')+".value==='第三方草稿'")
  console.log('PASS independent third-party identities, isolated storage and updated code without host rebuild')
}catch(error){
  if(app&&!app.main.closed){
    page=app.main
    console.error(await ui("[document.querySelector('.toast')?.textContent,document.body.innerText.slice(-450),[...document.querySelectorAll('[data-contribution]')].map(el=>el.dataset.contribution)]"))
    if(process.env.RMT_CENTER_SHOTS){
      const {result}=await app.main.send('Page.captureScreenshot',{format:'png'})
      if(result)await writeFile(path.join(process.env.RMT_CENTER_SHOTS,'workspace.png'),Buffer.from(result.data,'base64'))
    }
  }
  throw error
}finally{
  await app?.close()
  await rm(home,{recursive:true,force:true,maxRetries:5,retryDelay:200})
}
