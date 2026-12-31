// 真实工作区、服务与临时资料，只编辑不执行输入步骤。
import assert from 'node:assert/strict'
import {mkdtemp,rm,writeFile,mkdir,readFile} from 'node:fs/promises'
import {createServer} from 'node:net'
import os from 'node:os'
import path from 'node:path'
import {workspaceManagement} from '../helpers/workspace-management.mjs'
import {launch,trustFixtureMacro} from '../helpers/windows.mjs'
import {fixtureData} from '../helpers/plugin-data.mjs'

assert.ok(process.env.RMT_ARCHITECTURE_DESKTOP&&process.env.RMT_TEST_DISTRIBUTION==='1')
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-providers-'))
let app,page
async function open(){
  const socket=createServer()
  await new Promise(resolve=>socket.listen(0,'127.0.0.1',resolve))
  const {port}=socket.address()
  await new Promise(resolve=>socket.close(resolve))
  app=await launch({home,port})
  page=await app.main.workspace('rmt-macro')
  await page.wait('document.querySelector("[data-role=home-macro-new]")?.disabled===false')
}
const call=(method,params={})=>page.eval(`import('./protocol.js').then(({request})=>request(${JSON.stringify(method)},${JSON.stringify(params)}))`)
async function click(selector){
  const el='document.querySelector('+JSON.stringify(selector)+')'
  await page.wait(el+'&&!'+el+'.disabled&&!'+el+'.closest("[inert]")')
  await page.eval(el+'.click();true')
}
// 两个独立 stdio 程序均只回显文本，分别记录自己的调用。第二个另提供同名契约的下一主版本。
const first='probe',second='example-automation'
const programs=[
  "import {createInterface} from 'node:readline'\nimport {appendFileSync} from 'node:fs'\n"+
  "for await(const line of createInterface({input:process.stdin})){\n"+
  " const {method,id,params}=JSON.parse(line);if(id==null)continue\n"+
  " let result={};if(method==='initialize')result={protocolVersion:params.protocolVersion,serverInfo:{name:'left',version:'1'},capabilities:{tools:{}}}\n"+
  " if(method==='tools/list')result.tools=[{name:'echo',title:'左侧回显',description:'原样返回文字',annotations:{readOnlyHint:true,openWorldHint:false,destructiveHint:false},inputSchema:{type:'object',required:['text'],properties:{text:{type:'string'}},additionalProperties:false}}]\n"+
  " if(method==='tools/call'){const text=params.arguments.text;appendFileSync(process.env.PLUGIN_DATA+'/log',text+'\\n');result={content:[{type:'text',text}]}}\n"+
  " console.log(JSON.stringify({jsonrpc:'2.0',id,result}))\n}",
  "const fs=require('fs'),lines=require('readline').createInterface({input:process.stdin})\n"+
  "lines.on('line',line=>{const q=JSON.parse(line);if(!Object.hasOwn(q,'id'))return\n"+
  " const actions={initialize:()=>({protocolVersion:q.params.protocolVersion,serverInfo:{name:'right',version:'1'},capabilities:{tools:{}}}),\n"+
  " 'tools/list':()=>({tools:['repeat','future'].map(name=>({name,title:name,description:'文本回显',annotations:{openWorldHint:false,readOnlyHint:true,destructiveHint:false},inputSchema:{type:'object',properties:{text:{type:'string',maxLength:80}},required:['text'],additionalProperties:false}}))}),\n"+
  " 'tools/call':()=>{const t=q.params.arguments.text;fs.appendFileSync(process.env.PLUGIN_DATA+'/log',q.params.name+':'+t+'\\n');return t==='定位样本'?{structuredContent:{found:true,center_x:42,center_y:24},content:[{text:'定位成功',type:'text'}]}:{content:[{text:t,type:'text'}]}}}\n"+
  " process.stdout.write(JSON.stringify({jsonrpc:'2.0',id:q.id,result:actions[q.method]?.()??{}})+'\\n')})"
]
async function install(name,index){
  const root=path.join(home,'plugins',name),file=index?'right.cjs':'left.mjs'
  const schema='https://agent-plugins.org/schemas/1.1.0/'
  await mkdir(root,{recursive:true})
  const action=major=>({macro:true,locator:{space:'screen'},actionContract:{publisher:'fixture.local',id:'text/echo',major}})
  const toolMetadata={'local.rmt.actions.v1':index?{'desk/repeat':action(1),'desk/future':action(2)}:{'desk/echo':action(1)}}
  await writeFile(path.join(root,file),programs[index])
  await writeFile(path.join(root,'plugin.json'),JSON.stringify({$schema:schema+'plugin.schema.json',name,version:'1.0.0',
    extensions:{'local.rmt.workbench':{toolMetadata}}}))
  await writeFile(path.join(root,'mcp.json'),JSON.stringify({$schema:schema+'mcp.schema.json',
    mcpServers:{desk:{type:'stdio',command:'node',args:['${PLUGIN_ROOT}/'+file]}}}))
}
const log=name=>readFile(path.join(fixtureData(home,name),'log'),'utf8')
const read=async()=>(await call('macro.open')).library.items.find(m=>m.id==='demo').steps
async function run(id){
  await trustFixtureMacro(code=>page.eval(code),'demo')
  await page.eval("import('./protocol.js').then(({runtimeEvents})=>{window.finished=null;runtimeEvents.addEventListener('macro.done',({detail})=>window.finished=detail,{once:true});return true})")
  await call('macro.run',{id,macroId:'demo',revision:(await call('macro.open')).revision})
  const ended=await page.wait('window.finished')
  assert.equal(ended.id,id)
  assert.ok(!ended.error&&!ended.cancelled,JSON.stringify(ended))
}
try{
  await install(first,0)
  await install(second,1)
  await open()
  for(const name of [first,second])await workspaceManagement(app).toggle(name,true)
  page=await app.main.workspace('rmt-macro')
  const {library,revision}=await call('macro.open')
  const tool=(await call('tools.catalog')).tools.find(t=>t.plugin===first&&t.rawName==='echo')
  assert.ok(tool)
  const entry=(await call('macro.catalog')).find(t=>t.definition===tool.definition)
  assert.equal(entry.macro.actionContract.id,'text/echo')
  const steps=['left','right'].map(id=>({kind:'tool',id,plugin:first,server:tool.server,rawName:'echo',definition:entry.macroDefinition,args:{text:id}}))
  library.items.push({id:'demo',kind:'macro',name:'替换验证',steps})
  const target={id:'locate',kind:'target',scope:'desktop',locators:[
    {type:'plugin',plugin:first,server:tool.server,rawName:'echo',definition:entry.macroDefinition,args:{text:'定位样本'}},
    {type:'point',args:{x:17,y:19}}]}
  library.items.push({id:'find',kind:'macro',name:'定位验证',steps:[target]})
  library.items.push({id:'mixed',kind:'macro',name:'统一点击',steps:[{id:'combined',kind:'target',scope:'foreground',
    locators:[{type:'control',args:{name:'保存'}},{type:'point',args:{x:42,y:24}}]}]})
  await call('macro.put',{library,revision,operationId:crypto.randomUUID(),created:['demo','find','mixed'],referenceVersion:2})
  await app.close()
  app=null
  await open()
  await click('[data-macro-id=demo]')
  await click('[data-node-id=right] [data-role=macro-expand]')
  const area='[data-node-id=right] .mt-inherit'
  await click(area+' > summary')
  await click(area+' details summary')
  const preview=await page.eval('document.querySelector('+JSON.stringify(area)+').textContent')
  assert.ok(preview.includes('repeat')&&preview.includes('最长 80')&&!preview.includes('future'),preview)
  assert.deepEqual((await read()).map(s=>s.plugin),[first,first])
  await click(area+' [data-role=switch-provider]')
  await click('[data-role=macro-save]')
  await page.wait('document.querySelector("[data-role=macro-save]").textContent.includes("已保存")')
  assert.deepEqual((await read()).map(s=>s.plugin),[first,second])
  await run('two')
  assert.equal(await log(first),'left\n')
  assert.equal(await log(second),'repeat:right\n')
  console.log('通过：只切换第二步，跨主版本不列为直接替换，两个独立进程各收到本步原参数一次')
  await click('[data-macro-id=mixed]')
  await click('[data-node-id=combined] [data-role=macro-expand]')
  await page.wait('document.querySelector("[data-role=target-execution]")?.value===""')
  await page.eval(`(()=>{const el=document.querySelector('[data-role=target-execution]')
    el.value='click';el.dispatchEvent(new Event('change',{bubbles:true}));return true})()`)
  await click('[data-role=macro-save]')
  await page.wait('document.querySelector("[data-role=macro-save]").textContent.includes("已保存")')
  const mixed=(await call('macro.open')).library.items.find(m=>m.id==='mixed').steps[0]
  assert.equal(mixed.targetAction,'click')
  assert.deepEqual(mixed.locators.map(l=>l.type),['control','point'])
  console.log('旧混合定位链无默认选择，用户确认坐标点击后工作区和服务保留统一执行方式')
  await click('[data-macro-id=find]')
  await click('[data-node-id=locate] [data-role=macro-expand]')
  const locator=async()=>(await call('macro.open')).library.items.find(m=>m.id==='find').steps[0]
  await page.eval(`(()=>{const el=document.querySelector('[data-role=target-plugin]')
    el.value=[...el.options].find(o=>o.textContent.includes('repeat')).value
    el.dispatchEvent(new Event('change',{bubbles:true}));return true})()`)
  assert.equal((await locator()).locators[0].plugin,first)
  await click('[data-role=target-confirm-provider]')
  await click('[data-role=macro-save]')
  await page.wait('document.querySelector("[data-role=macro-save]").textContent.includes("已保存")')
  const changed=await locator()
  assert.equal(changed.locators[0].plugin,second)
  assert.deepEqual(changed.locators[0].args,target.locators[0].args)
  assert.deepEqual(changed.locators[1],target.locators[1])
  await click('[data-role=target-test]')
  await page.wait('document.querySelector("[data-role=target-result]")?.textContent.includes("42, 24")')
  assert.equal(await log(first),'left\n')
  assert.equal(await log(second),'repeat:right\nrepeat:定位样本\n')
  console.log('通过：原参数切换独立定位提供方，备用坐标不变，实测仅定位到 42,24 不执行输入')
  await workspaceManagement(app).toggle(second,false,'替换验证')
  page=await app.main.workspace('rmt-macro')
  assert.deepEqual((await read()).map(s=>s.plugin),[first,second])
  assert.ok(!(await call('tools.catalog')).tools.some(t=>t.plugin===second))
  await assert.rejects(call('macro.run',{id:'removed',macroId:'demo',revision:(await call('macro.open')).revision}))
  assert.equal(await log(first),'left\n')
  assert.equal(await log(second),'repeat:right\nrepeat:定位样本\n')
  console.log('通过：停用第二方保留原绑定，预检失败不调用第一方')
}catch(error){
  console.error(await app?.main.eval('document.querySelector(".updates-body")?.innerText?.slice(0,450)').catch(()=>null))
  console.error(await page?.eval('document.querySelector("[data-node-id=locate]")?.textContent?.slice(0,500)').catch(()=>null))
  throw error
}finally{
  await app?.close()
  assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
  await rm(home,{recursive:true,force:true,maxRetries:8,retryDelay:200})
}
