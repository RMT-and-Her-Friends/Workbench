import assert from 'node:assert/strict'
import {cp,mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {launch,getTargets,setValue} from './windows.mjs'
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
const toggle=async(name,enabled)=>{
  const root='document.querySelector(".update-row[data-plugin='+name+']")'
  const action=enabled?'enable':'disable'
  const btn=id=>root+'?.querySelector("[data-role=updates-'+id+']")'
  page=app.main
  await ui("document.querySelector('.workspace-tabs button')?.click();true")
  await click('updates')
  await wait(btn(action)+'?.getClientRects().length&&!'+btn(action)+'.disabled')
  await ui(btn(action)+'.click();true')
  if(enabled)await click('updates-confirm')
  await wait(btn(enabled?'disable':'enable')+'?.getClientRects().length')
  await click('updates-close')
}
async function transfer(name,source,deny=false){
  page=app.main
  const row='document.querySelector(".update-row[data-plugin='+name+']")'
  const enabled=row+'?.querySelector("[data-role=updates-enable]")'
  await ui("document.querySelector('.workspace-tabs button')?.click();true")
  await click('updates')
  const button=row+'?.querySelector("[data-role=updates-retained]")'
  await wait(button+'?.getClientRects().length')
  await ui(button+'.click();true')
  const choice=`document.querySelector('[data-origin="${source}"] [data-role=updates-transfer]')`
  await wait(choice+'?.getClientRects().length')
  const reviews=()=>app.reviews.filter(r=>r.kind==='storage')
  const before=reviews().length
  if(deny)app.denyNextReview('storage')
  await ui(choice+'.click();true')
  await wait(enabled+'?.getClientRects().length')
  if(app.denyNextReview){
    assert.equal(reviews().length,before+1)
    assert.ok(reviews().at(-1).text.includes('目标插件　'+name))
    assert.ok(!reviews().at(-1).text.includes('第三方草稿'))
  }
  await click('updates-close')
}
const check=async(chat,macro)=>{
  page=app.main
  for(const [id,enabled] of [['rmt-chat',chat],['rmt-macro',macro]]){
    const frame=`document.querySelector('iframe[title="${id}"]')`
    await wait('!!'+frame+'==='+enabled)
    if(enabled)assert.equal(await ui(frame+'.contentDocument===null&&'+frame+'.sandbox.value==="allow-scripts allow-forms"'),true)
  }
  assert.equal(await ui("document.querySelector('[data-role=composer],[data-role=macro-new]')===null"),true)
  if(chat||macro)page=await app.main.workspace(chat&&!macro?'rmt-chat':'rmt-macro')
}
try{
  assert.equal((await getTargets(port)).length,0)
  app=await launch({home,port})
  await check(true,true)
  console.log('PASS four independent UI plugins mounted by the packaged shell')
  await setValue(await app.main.workspace('rmt-chat'),'[data-role=composer]','独立插件草稿')
  await toggle('rmt-chat',false)
  await check(false,true)
  await click('home-example')
  await click('macro-run')
  await wait(role('macro-status')+'.dataset.state==="success"')
  console.log('PASS create and run a macro without the chat plugin')
  await toggle('rmt-macro',false)
  await check(false,false)
  await click('journal-toggle')
  await click('journal-toggle')
  await app.close()
  app=await launch({home,port})
  await check(false,false)
  console.log('PASS standalone shell, journal, plugin manager and persisted choices')
  await toggle('rmt-chat',true)
  await check(true,false)
  await wait("document.querySelector('[data-role=draft-item]')?.textContent.includes('独立插件草稿')||"+role('composer')+".value==='独立插件草稿'")
  await click('new-chat')
  await click('settings')
  await wait("!!document.querySelector('#settings[open]')")
  await ui("document.querySelector('#settings').close();true")
  console.log('PASS chat drafts and settings without the macro plugin')
  await toggle('rmt-macro',true)
  await check(true,true)
  await wait("!!document.querySelector('[data-macro-id]')")
  await toggle('rmt-macro',false)
  await toggle('rmt-macro',true)
  await check(true,true)
  await click('macro-launcher')
  await wait("document.querySelectorAll('#macro-launcher').length===1")
  console.log('PASS restored macro library and repeated workspace reload')
  await toggle('rmt-macro',false)
  await toggle('rmt-chat',false)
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
  const copies=[['rmt-chat','example-chat'],['rmt-macro','example-editor']]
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
  page=await app.main.workspace('example-chat')
  await wait('!!'+role('composer'))
  assert.equal(await ui(role('composer')+'.value'),'')
  await setValue(page,'[data-role=composer]','第三方草稿')
  await toggle('example-chat',false)
  await app.close()
  const original=fixtureData(home,'example-chat','workspace.json')
  const owner=path.basename(path.dirname(original))
  const bytes=await readFile(original,'utf8')
  assert.ok(bytes.includes('第三方草稿'))
  const dir=path.join(home,'plugins','example-chat')
  const manifest=path.join(dir,'plugin.json'),entry=path.join(dir,'main.js')
  const spec=JSON.parse(await readFile(manifest,'utf8'))
  spec.version='2.0.1'
  await writeFile(manifest,JSON.stringify(spec))
  await writeFile(entry,await readFile(entry,'utf8')+"\ndocument.body.dataset.version='2.0.1'\n")
  app=await launch({home,port})
  await toggle('example-chat',true)
  page=await app.main.workspace('example-chat')
  await wait("document.body.dataset.version==='2.0.1'")
  const isolated=async()=>{
    await wait('!!'+role('composer'))
    assert.equal(await ui(role('composer')+'.value'),'')
    assert.equal(await ui("document.body.innerText.includes('第三方草稿')"),false)
  }
  await isolated()
  await toggle('example-chat',false)
  if(app.denyNextReview){
    await transfer('example-chat',owner,true)
    await toggle('example-chat',true)
    page=await app.main.workspace('example-chat')
    await isolated()
    await toggle('example-chat',false)
    console.log('PASS denied transfer leaves the original draft private after reactivation')
  }
  await transfer('example-chat',owner)
  await toggle('example-chat',true)
  page=await app.main.workspace('example-chat')
  assert.equal(await readFile(original,'utf8'),bytes)
  console.log('PASS changed code gets no drafts by name, approved transfer preserves the old file')
  await wait(role('draft-item')+"?.textContent.includes('第三方草稿')")
  await click('draft-item')
  await wait(role('composer')+".value==='第三方草稿'")
  await click('settings')
  await wait("!!document.querySelector('#settings[open]')")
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
