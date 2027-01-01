// 隔离资料中的真宏包。第一步会写入共享变量，以便发现任何意外执行。
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,policySource,setValue,sleep} from '../helpers/windows.mjs'

assert.match(process.env.RMT_ARCHITECTURE_DESKTOP||'',/^RmtArchitecture-/)
assert.equal(process.env.RMT_REVIEW_FIXTURES,'1')
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-import-diagnostics-')),port=9681
const output=path.resolve('dist/import-diagnostics'),sample=path.join(home,'sample.txt')
const marker='导入样例已运行',evidence={windows:os.release(),node:process.version}
const role=id=>'[data-role="'+id+'"]'
const q=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const policy='.security[open] '+role('tool-policy')+'[data-tool="read_file"]'
const blocked=role('package-dependencies')+' .mp-dependency[data-state="blocked"]'
const dialog='dialog[open] '+role('run-dependencies')
let app,page
const call=(method,params={})=>page.eval("import('./protocol.js').then(m=>m.request("+JSON.stringify(method)+','+JSON.stringify(params)+'))')
const tool=async()=>(await call('tools.catalog')).tools.find(t=>t.plugin==='rmt-files'&&t.rawName==='read_file')
const digest=async()=>createHash('sha256').update(await readFile(path.join(home,'plugins.permissions.json'))).digest('hex')
async function click(selector){
  const node=q(selector)
  await page.wait(node+'?.getClientRects().length&&!'+node+'.disabled&&!'+node+'.closest("[inert]")')
  await page.eval(node+'.click();true')
}
async function change(source,value){
  const node=q(policy)
  await page.wait(node+'?.dataset.source==='+JSON.stringify(source)+'&&!'+node+'.disabled')
  await page.eval(node+'.dataset.previous="true";true')
  await setValue(page,policy,value,'change')
  await page.wait(node+'?.value==='+JSON.stringify(value)+'&&!'+node+'.dataset.previous')
}
async function manage(button){
  await click(button)
  await page.wait(q(policy)+'?.dataset.source==="global"')
  assert.equal(await page.eval(q(policy)+'.value'),'deny')
}
async function issue(selector){
  await page.wait(q(selector)+'?.getClientRects().length')
  const text=await page.eval(q(selector)+'.innerText')
  for(const part of ['第 3 步','读取文本文件','工具已禁用','此工具已被全局禁用。'])assert.ok(text.includes(part),text)
  return text
}
try{
  assert.equal((await getTargets(port)).length,0)
  await writeFile(sample,'隔离样例')
  app=await launch({home,port})
  page=app.main
  await page.wait('!!document.querySelector(\'button[data-workspace="rmt-macro"]\')')
  page=await app.main.workspace('rmt-macro')
  await page.wait(q(role('home-macro-new'))+'?.disabled===false')
  if(await page.eval('document.body.classList.contains("collapsed")'))await click(role('sidebar-toggle'))
  const source=await policySource(app.main)
  const {plugin,server,rawName,definition}=await tool()
  const binding=(await call('macro.catalog')).find(t=>t.definition===definition)
  assert.ok(binding?.macroDefinition)
  const {version,stamp}=(await call('tools.catalog')).plugins.find(p=>p.name===plugin)
  evidence.tool={plugin,version,stamp,server,rawName,definition,macroDefinition:binding.macroDefinition,source}
  await click(role('security'))
  await click('.security button[data-tab="'+source+'"]')
  await change(source,'prompt')
  evidence.original=(await tool()).policies[source]
  assert.equal(evidence.original.policy,'prompt')
  await click('.security button[data-tab="global"]')
  await change('global','deny')
  await click(role('security-done'))
  const denied=await tool()
  assert.ok(denied.globalDeny&&denied.policies[source].blocked)
  evidence.before=await digest()
  await page.eval(`import('./protocol.js').then(({runtimeEvents})=>{
    window.executions={started:0,step:0,task:0,done:0}
    for(const key in executions)runtimeEvents.addEventListener('macro.'+key,()=>executions[key]++)
  })`)
  const third={kind:'tool',id:'read',plugin,server,rawName,definition:binding.macroDefinition,args:{path:sample}}
  const data={version:1,format:'rmt-workbench-library',name:'导入诊断',roots:['main'],items:[
    {kind:'macro',id:'main',name:'核对样例',parent:null,triggers:[{kind:'interval',id:'timer',seconds:1,enabled:true}],
      steps:[{kind:'variable',id:'mark',scope:'shared',name:marker,op:'set',value:true},
        {kind:'variable',id:'count',scope:'macro',name:'计数',op:'set',value:1},third]}
  ]}
  await page.eval(`(()=>{
    const input=${q(role('macro-bundle'))},files=new DataTransfer()
    files.items.add(new File([${JSON.stringify(JSON.stringify(data))}],'sample.macro.json',{type:'application/json'}))
    input.files=files.files
    input.dispatchEvent(new Event('change'))
    return true
  })()`)
  evidence.preview=await issue(blocked)
  assert.equal(await page.eval(q(role('action-confirm'))+'.innerText'),'保留宏')
  await manage(blocked+' '+role('package-manage'))
  await click(role('security-done'))
  await click(role('package-recheck'))
  await page.wait(q(role('package-recheck'))+'.disabled===false')
  assert.equal(await issue(blocked),evidence.preview)
  await click(role('action-confirm'))
  await page.wait('!'+q('#macro-pop')+'.open')
  const {revision,library}=await call('macro.open')
  const saved=library.items.find(m=>m.name==='核对样例')
  assert.equal(saved.steps[0].name,marker)
  assert.equal(saved.steps.length,3)
  const read=saved.steps[2]
  assert.ok(!read.disabled)
  for(const key of ['plugin','server','rawName','definition','args'])assert.deepEqual(read[key],third[key])
  assert.equal(saved.triggers.length,1)
  assert.equal(saved.triggers[0].enabled,false)
  evidence.saved={revision,macro:saved.id,third:read.id,triggers:saved.triggers}
  evidence.afterImport=await digest()
  assert.equal(evidence.afterImport,evidence.before)
  assert.ok((await tool()).globalDeny)
  await click(role('macro-run'))
  evidence.preflight=await issue(dialog)
  await click(dialog+' '+role('dependency-locate'))
  await click('[data-macro-id="'+saved.id+'"] + '+role('macro-menu'))
  await click(role('macro-dependencies'))
  assert.equal(await issue(dialog),evidence.preflight)
  await manage(dialog+' '+role('dependency-manage'))
  await change('global','inherit')
  await click(role('security-done'))
  await click(dialog+' '+role('dependency-recheck'))
  await page.wait(q(dialog)+'?.innerText.includes("已通过")')
  evidence.rechecked=await page.eval(q(dialog)+'.innerText')
  await click(dialog+' '+role('dependency-locate'))
  const card='[data-node-id="'+read.id+'"]'
  await page.wait('!'+q(dialog)+'&&'+q(card+' '+role('macro-expand'))+'?.ariaExpanded==="true"')
  assert.equal(await page.eval(q(card+' [data-param="path"]')+'.value'),sample)
  const restored=await tool()
  assert.equal(restored.globalDeny,false)
  evidence.restored=restored.policies[source]
  assert.deepEqual(evidence.restored,evidence.original)
  // 覆盖原包的一次定时周期，同时检查首次写入与宏事件。
  await sleep(1250)
  assert.equal((await call('macro.open')).revision,revision)
  assert.ok(!Object.hasOwn((await call('macro.shared',{op:'list'})).variables,marker))
  evidence.executions=await page.eval('executions')
  assert.deepEqual(evidence.executions,{started:0,step:0,task:0,done:0})
  await mkdir(output,{recursive:true})
  await writeFile(path.join(output,'evidence.json'),JSON.stringify(evidence,null,2)+'\n')
  console.log('通过：第 3 步工具已禁用，导入保留策略并关闭定时触发，恢复原策略后复检未执行',evidence.executions)
}catch(error){
  if(app)console.error(app.reviews.slice(-2),await page?.eval('document.body.innerText.slice(-1300)').catch(()=>''),app.logs)
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-import-diagnostics-'))
    await rm(home,{recursive:true,force:true,maxRetries:8,retryDelay:300})
  }
}
