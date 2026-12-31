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
  async function upload(file){
    const dom=await ui.send('DOM.getDocument')
    const picker=await ui.send('DOM.querySelector',{nodeId:dom.result.root.nodeId,selector:'[data-role=updates-file]'})
    await ui.send('DOM.setFileInputFiles',{nodeId:picker.result.nodeId,files:[file]})
    await ui.wait('!!'+role('trust'))
  }
  await upload(file)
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
  const mixed=create('tasks','mixed-meter','混合计数')
  const doc=JSON.parse(mixed['plugin.json']),ext=doc.extensions['local.rmt.workbench']
  ext.requires.runtime={node:'>=22'}
  ext.frontend.requiresServices={echo:1}
  ext.runtimeService={api:1,script:'server.mjs',background:true,provides:{echo:1},
    contract:{requires:['echo.read'],operations:{say:{timeout:30000}}}}
  mixed['plugin.json']=JSON.stringify(doc)
  const marker=path.join(base,'exit.txt')
  mixed['server.mjs']="import {writeFileSync} from 'node:fs';writeFileSync("+JSON.stringify(marker)+",'started');process.exit(1)"
  for(const [name,text] of Object.entries(mixed))await writeFile(path.join(base,name),text)
  const zip=path.join(base,'mixed-meter.zip')
  execFileSync('tar.exe',['-a','-cf',zip,'--',...Object.keys(mixed)],{cwd:base,windowsHide:true})
  await upload(zip)
  const details=await ui.eval('document.querySelector(".updates-body").textContent')
  for(const item of ['必需 · echo v1','同包 mixed-meter','可选 · tasks.navigation','后台启动','node','当前账户','独立通信通道'])
    assert.ok(details.includes(item),details)
  await click('trust')
  await click('confirm')
  await click('allow-frontend')
  await click('confirm')
  const row=(name,id)=>'document.querySelector(\'[data-plugin="'+name+'"] [data-role="updates-'+id+'"]\')'
  async function change(name,id){
    const selector=row(name,id)
    await ui.wait(idle+' && !!'+selector)
    await ui.eval(selector+'.click();true')
  }
  const list="import('./protocol.js').then(m=>m.request('services.list',{}))"
  await ui.wait(idle+' && !!'+row('mixed-meter','disable'))
  assert.equal((await ui.eval(list)).some(s=>s.plugin==='mixed-meter'),false)
  await assert.rejects(readFile(marker),{code:'ENOENT'})
  assert.match(await ui.eval(row('mixed-meter','disable')+'.closest("[data-plugin]").textContent'),/已安装但未就绪.*缺少匹配/)
  await change('mixed-meter','disable')
  await change('mixed-meter','enable')
  await click('allow-service')
  await click('confirm')
  await ui.wait(idle+' && !!'+row('mixed-meter','disable'))
  await ui.wait(list+".then(rows=>rows.some(s=>s.plugin==='mixed-meter'&&['terminated','disconnected','unconfirmed'].includes(s.health.status)))")
  assert.equal(await readFile(marker,'utf8'),'started')
  assert.match(app.reviews.at(-1).text,/仅启用所选服务，不加载界面/)
  await change('task-meter','disable')
  await ui.wait(idle+' && '+count+'===0')
  await change('task-meter','enable')
  await click('confirm')
  await ui.wait(idle+' && '+count+'===1')
  console.log('PASS mixed-meter 1.0.0',createHash('sha256').update(await readFile(zip)).digest('hex'),
    'UI only, missing required, service only, process exit, task-meter off/on')
}catch(error){
  if(app)console.error(app.reviews,await app.main.eval('document.body.innerText.slice(-900)').catch(()=>''),app.logs)
  throw error
}finally{
  try{await app?.close()}finally{await rm(base,{recursive:true,force:true,maxRetries:8,retryDelay:300})}
}
