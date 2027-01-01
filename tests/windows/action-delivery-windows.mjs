// 两份原样模板在仓库外生成。隔离桌面只处理文本，用宏返回值核对真正执行的提供方。
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {createHash} from 'node:crypto'
import {copyFileSync,mkdirSync,mkdtempSync,readFileSync,rmSync,writeFileSync} from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,promptMacroTools,setValue,trustFixtureMacro} from '../helpers/windows.mjs'
import {workspaceManagement} from '../helpers/workspace-management.mjs'

assert.match(process.env.RMT_ARCHITECTURE_DESKTOP||'',/^RmtArchitecture-/)
assert.equal(process.env.RMT_REVIEW_FIXTURES,'1')
const archive=path.resolve('dist/rmt-plugin-kit-1.7.0.zip'),output=path.resolve('dist/action-delivery')
const digest=file=>createHash('sha256').update(readFileSync(file)).digest('hex')
const evidence={windows:os.release(),node:process.version,kit:digest(archive),packages:[],runs:[]}
const base=mkdtempSync(path.join(os.tmpdir(),'rmt-action-delivery-')),port=9680
const home=path.join(base,'home'),kit=path.join(base,'kit'),opts={cwd:base,encoding:'utf8',windowsHide:true}
const cli=(...args)=>JSON.parse(execFileSync(process.execPath,[path.join(kit,'rmt.mjs'),'--json',...args],opts))
const original='label-text',alternative='label-compact',args={text:'  甲乙  ',prefix:'样例/'}
const contract={publisher:'sample.lab',id:'text/label',major:1}
const role=id=>'[data-role="'+id+'"]'
const q=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const card='[data-node-id=label]',area=card+' .mt-inherit'
const idle='!document.querySelector(".updates-body").inert'
let app,page
const call=(method,params={})=>page.eval("import('./protocol.js').then(m=>m.request("+JSON.stringify(method)+','+JSON.stringify(params)+'))')
const step=async()=>(await call('macro.open')).library.items.find(m=>m.id==='demo').steps[0]
async function click(selector){
  const node=q(selector)
  await page.wait(node+'?.getClientRects().length&&!'+node+'.disabled&&!'+node+'.closest("[inert]")')
  await page.eval(node+'.click();true')
}
async function open(){
  if(app)await app.close()
  app=await launch({home,port})
  page=app.main
  await click('.workspace-tabs button:not([data-workspace])')
  if(await page.eval('document.body.classList.contains("collapsed")'))await click(role('sidebar-toggle'))
}
async function editor(){
  page=await app.main.workspace('rmt-macro')
  await page.wait(q(role('home-macro-new'))+'?.disabled===false')
  await page.eval(`import('./protocol.js').then(({runtimeEvents})=>{
    window.trace={debug:[],done:[]}
    for(const key in trace)runtimeEvents.addEventListener('macro.'+key,({detail})=>trace[key].push(detail))
  })`)
}
async function install(dir,template,name,version){
  assert.equal(cli('init',dir,template).status,'created')
  const checked=cli('check',dir),packed=cli('pack',dir)
  assert.equal(checked.status,'checked')
  assert.equal(checked.execution,'notRun')
  assert.deepEqual(checked.macroActions,[{id:'local/label',status:'unauthorized'}])
  assert.equal(packed.status,'packed')
  assert.deepEqual(packed.project,checked.project)
  assert.equal(packed.file,name+'-'+version+'.zip')
  const zip=path.join(base,dir,packed.file)
  assert.equal(digest(zip),packed.sha256)
  const files=execFileSync('tar.exe',['-tf',zip],opts).trim().split(/\r?\n/).sort()
  assert.deepEqual(files,['LICENSE','main.mjs','mcp.json','plugin.json','plugin.mjs','rmt-tool.mjs','tasks.mjs'])
  copyFileSync(zip,path.join(output,packed.file))
  await click(role('updates'))
  await page.wait(idle+'&&!!'+q(role('updates-choose')))
  const dom=await page.send('DOM.getDocument')
  const picker=await page.send('DOM.querySelector',{nodeId:dom.result.root.nodeId,selector:role('updates-file')})
  await page.send('DOM.setFileInputFiles',{nodeId:picker.result.nodeId,files:[zip]})
  await page.wait(idle+'&&!!'+q(role('updates-trust')))
  assert.ok((await page.eval(q('.updates-body')+'.textContent')).includes(packed.sha256))
  await click(role('updates-trust'))
  await click(role('updates-confirm'))
  await page.wait(idle+'&&!!'+q('[data-plugin="'+name+'"] '+role('updates-disable')))
  await click(role('updates-close'))
  const catalog=await page.eval(`import('./protocol.js').then(async({request,runtimeEvents})=>{
    const detail=await request('plugins.refresh')
    runtimeEvents.dispatchEvent(new CustomEvent('tools.changed',{detail}))
    return detail
  })`)
  const p=catalog.plugins.find(p=>p.name===name)
  assert.ok(p.enabled&&p.version===version)
  assert.ok(app.reviews.some(r=>r.kind==='enable'&&r.text.includes('内容指纹　'+p.stamp)))
  const tools=catalog.tools.filter(t=>t.plugin===name)
  assert.deepEqual(tools.map(t=>t.rawName),['label'])
  evidence.packages.push({...checked.project,files,stamp:p.stamp,sha256:packed.sha256,definition:tools[0].definition})
  return tools[0]
}
async function save(){
  await page.eval(q(role('macro-save'))+'.click();true')
  await page.wait(q(role('macro-save'))+'.textContent.includes("已保存")')
}
async function expand(){
  const toggle=card+' '+role('macro-expand')
  await page.wait('!!'+q(toggle))
  if(await page.eval(q(toggle)+'.ariaExpanded!=="true"'))await click(toggle)
}
async function preview(){
  await expand()
  if(!await page.eval(q(area)+'.open'))await click(area+' > summary')
  await click(area+' details summary')
  return page.eval(q(area+' details')+'.textContent')
}
async function confirm(provider){
  await click(area+' '+role('switch-provider'))
  await save()
  const saved=await step()
  assert.equal(saved.plugin,provider)
  assert.equal(saved.actionForm.plugin,provider)
  assert.deepEqual(saved.args,args)
  return saved
}
async function result(source){
  const done=await page.wait('trace.done[0]')
  assert.ok(done.returned&&!done.error&&!done.cancelled,JSON.stringify(done))
  const output=JSON.parse(done.returnValue)
  assert.deepEqual(output,{source,value:args.prefix+(source===original?args.text:args.text.trim())})
  evidence.runs.push({id:done.id,output})
  return done.id
}
try{
  mkdirSync(kit)
  mkdirSync(output,{recursive:true})
  execFileSync('tar.exe',['-xf',archive,'-C',kit],opts)
  assert.equal((await getTargets(port)).length,0)
  await open()
  const left=await install('left','action',original,'1.0.0')
  const right=await install('right','action-alt',alternative,'1.1.0')
  await click(role('extensions'))
  await click(role('extension-open')+'[data-plugin="label-compact"][data-view="compare"]')
  await page.wait(q('#extension-page')+'?.innerText.includes("原授权不随切换转移")')
  evidence.compare=await page.eval(q('#extension-page')+'.innerText')
  for(const part of ['实现与版本','语义','参数','可用范围','授权','1.0.0','1.1.0'])assert.ok(evidence.compare.includes(part),evidence.compare)
  await click('#extension-page '+role('extension-close'))
  await editor()
  const catalog=await call('macro.catalog')
  const [a,b]=[left,right].map(tool=>catalog.find(t=>t.definition===tool.definition))
  for(const entry of [a,b])assert.deepEqual(entry.macro.actionContract,contract)
  const {library,revision}=await call('macro.open')
  const finish={kind:'return',id:'done',value:{$var:'answer'}}
  library.items.push({kind:'macro',id:'demo',name:'标签验证',steps:[
    {id:'label',kind:'tool',plugin:original,server:left.server,rawName:'label',definition:a.macroDefinition,args:{text:'原文'},saveAs:'answer'},finish
  ]},{kind:'macro',id:'parent',name:'同步调用',steps:[
    {kind:'call',id:'invoke',macroId:'demo',args:{},mode:'sync',saveAs:'answer'},finish
  ]})
  await call('macro.put',{library,revision,referenceVersion:2,created:['demo','parent'],operationId:crypto.randomUUID()})
  await open()
  await editor()
  await click('[data-macro-id=demo]')
  await expand()
  for(const [key,value] of Object.entries(args))await setValue(page,card+' [data-param="'+key+'"]',value)
  await save()
  evidence.edited=await step()
  assert.deepEqual(evidence.edited.args,args)
  assert.equal(evidence.edited.plugin,original)
  assert.deepEqual(evidence.edited.actionForm.macro.actionContract,contract)
  assert.equal(evidence.edited.actionForm.parameters.properties.text.maxLength,120)
  for(const id of ['demo','parent'])await trustFixtureMacro(code=>page.eval(code),id)
  // 在父宏首步暂停，子宏可独立编辑。当前同步调用必须继续使用启动时的目标。
  const id='snapshot'
  await call('macro.run',{id,macroId:'parent',revision:(await call('macro.open')).revision,debug:true})
  const paused=await page.wait('trace.debug.find(e=>e.id==="snapshot"&&e.state==="paused")')
  // Editing parameters invalidates the existing preview. Reopen the step to
  // review the exact values saved before this run.
  await click(card+' '+role('macro-expand'))
  const livePreview=await preview()
  assert.ok(livePreview.includes(args.text),livePreview)
  evidence.duringRun=await confirm(alternative)
  await call('macro.debug',{id,action:'continue',pauseId:paused.pauseId})
  assert.equal(await result(original),id)
  await preview()
  const restored=await confirm(original)
  await workspaceManagement(app).toggle(original,false,'标签验证')
  page=app.main
  await click(role('updates'))
  await click('[data-plugin="label-text"] '+role('updates-remove'))
  await click(role('updates-confirm'))
  await page.wait(idle+'&&!!'+q('[data-plugin="label-compact"]')+'&&!'+q('[data-plugin="label-text"]'))
  await click(role('updates-close'))
  assert.ok(!(await call('updates.status')).plugins.some(p=>p.name===original))
  await open()
  await promptMacroTools(app.main,alternative,'label')
  await editor()
  await click('[data-macro-id=demo]')
  await expand()
  assert.deepEqual(await step(),restored)
  evidence.offline=await page.eval(q(card)+'.textContent')
  for(const part of ['工具不可用','离线声明','参数未校验','120'])assert.ok(evidence.offline.includes(part),evidence.offline)
  assert.deepEqual(JSON.parse(await page.eval(q(card+' textarea[aria-label="高级编辑原始参数"]')+'.value')),args)
  evidence.blocked=await page.eval(`import('./protocol.js').then(async({request})=>{
    const {revision}=await request('macro.open')
    return request('macro.run',{id:'missing',macroId:'demo',revision}).then(()=>null,e=>e.detail||e.message)
  })`)
  assert.match(evidence.blocked,/不可用|已禁止|未安装/)
  evidence.diff=await preview()
  for(const part of [alternative,'sample.lab','text/label','最长 120','最长 80',args.text])
    assert.ok(evidence.diff.includes(part),evidence.diff)
  await click(area+' details summary')
  assert.equal(await page.eval(q(area+' details')+'.open'),false)
  evidence.declined=await step()
  assert.deepEqual(evidence.declined,restored)
  await click(area+' details summary')
  evidence.switched=await confirm(alternative)
  assert.equal(evidence.switched.definition,b.macroDefinition)
  assert.equal(evidence.switched.actionForm.parameters.properties.text.maxLength,80)
  await trustFixtureMacro(code=>page.eval(code),'demo')
  await page.eval('trace.done=[];true')
  await click(role('macro-run'))
  await click(role('macro-once'))
  await result(alternative)
  writeFileSync(path.join(output,'evidence.json'),JSON.stringify(evidence,null,2)+'\n')
  console.log('通过：独立宏动作、同步运行快照、卸载重开、保留原绑定、确认切换与单次授权',evidence.runs)
}catch(error){
  if(app)console.error(app.reviews.slice(-2),await page?.eval('document.body.innerText.slice(-1300)').catch(()=>''),app.logs)
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(base),path.resolve(os.tmpdir()))
    assert.ok(path.basename(base).startsWith('rmt-action-delivery-'))
    rmSync(base,{recursive:true,force:true,maxRetries:8,retryDelay:300})
  }
}
