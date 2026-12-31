import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {createHash} from 'node:crypto'
import {copyFile,mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {create} from '../../packs/plugin-studio/templates.js'
import {launch} from '../helpers/windows.mjs'

assert.match(process.env.RMT_ARCHITECTURE_DESKTOP||'',/^RmtArchitecture-/)
assert.equal(process.env.RMT_REVIEW_FIXTURES,'1')
const base=await mkdtemp(path.join(os.tmpdir(),'rmt-install-preview-'))
const source=path.dirname(process.env.RMT_WORKBENCH_EXE)
const home=path.join(base,'home'),dist=path.join(base,'app'),file=path.join(base,'task-meter.zip')
let app
try{
  await mkdir(path.join(dist,'plugins'),{recursive:true})
  for(const asset of ['rmt-workbench.exe','vcruntime140.dll','vcruntime140_1.dll','plugins/rmt-workbench-ui.zip'])
    await copyFile(path.join(source,asset),path.join(dist,asset))
  const files=create('tasks','task-meter','任务计数')
  for(const [name,text] of Object.entries(files))await writeFile(path.join(base,name),text)
  execFileSync('tar.exe',['-a','-cf',file,'--',...Object.keys(files)],{cwd:base,windowsHide:true})
  const digest=createHash('sha256').update(await readFile(file)).digest('hex')
  app=await launch({home,port:9671,executable:path.join(dist,'rmt-workbench.exe')})
  const ui=app.main
  const role=id=>'document.querySelector("[data-role=updates-'+id+']")'
  const idle='!document.querySelector(".updates-body").inert'
  const count='[...document.querySelectorAll("button")].filter(b=>b.textContent==="进行中 0").length'
  async function click(id){
    const el=role(id)
    await ui.wait(idle+' && '+el+'?.getClientRects().length && !'+el+'.disabled')
    await ui.eval(el+'.click();true')
  }
  await ui.eval('document.querySelector("[data-role=updates]").click();true')
  await ui.wait(idle+' && !!'+role('choose'))
  const dom=await ui.send('DOM.getDocument')
  const picker=await ui.send('DOM.querySelector',{nodeId:dom.result.root.nodeId,selector:'[data-role=updates-file]'})
  await ui.send('DOM.setFileInputFiles',{nodeId:picker.result.nodeId,files:[file]})
  await ui.wait('!!'+role('trust'))
  const preview=await ui.eval('document.querySelector(".updates-body").textContent')
  for(const part of [digest,'本地文件','1.0.0','titlebar','tasks.summary','跨来源','进度','未申请 tasks.control','tasks.navigation'])
    assert.ok(preview.includes(part),preview)
  assert.equal(await ui.eval(role('trust')+'.checked'),false)
  await click('confirm')
  await ui.wait(idle+' && !!'+role('enable')+' && !!'+role('choose-provider'))
  assert.equal(await ui.eval(count),0)
  app.denyNextReview('enable')
  await click('enable')
  await click('confirm')
  await ui.wait(idle+' && !!'+role('enable')+' && document.querySelector(".updates-status").dataset.error==="true"')
  assert.equal(await ui.eval(count),0)
  assert.match(app.reviews.at(-1).text,/本地目录/)
  for(const expected of [1,0,1]){
    await click(expected?'enable':'disable')
    if(expected)await click('confirm')
    await ui.wait(idle+' && !!'+role(expected?'disable':'enable')+' && '+count+'==='+expected)
  }
  console.log('PASS task-meter 1.0.0',digest,'install off, denied, enabled, disabled, enabled: 0/0/1/0/1',app.reviews)
}catch(error){
  if(app)console.error(app.reviews,await app.main.eval('document.body.innerText.slice(-900)').catch(()=>''),app.logs)
  throw error
}finally{
  try{await app?.close()}finally{await rm(base,{recursive:true,force:true,maxRetries:8,retryDelay:300})}
}
