// 真实工作区、服务与临时资料，只编辑不执行输入步骤。
import assert from 'node:assert/strict'
import {macroExchange} from '../helpers/plugin-data.mjs'
import {createHash} from 'node:crypto'
import {mkdtemp,rm,readFile} from 'node:fs/promises'
import {createServer} from 'node:net'
import os from 'node:os'
import path from 'node:path'
import {launch} from '../helpers/windows.mjs'
import {exportPackage} from '../../packs/macro/package-graph.js'

assert.ok(process.env.RMT_ARCHITECTURE_DESKTOP&&process.env.RMT_TEST_DISTRIBUTION==='1')
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-move-'))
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
try{
  await open()
  const {revision,library}=await call('macro.open')
  const tool=(await call('tools.catalog')).tools.find(t=>t.plugin==='rmt-input'&&t.rawName==='press_key')
  assert.ok(tool)
  const binding=(await call('macro.catalog')).find(t=>t.definition===tool.definition)
  assert.ok(binding?.macro?.inheritable.includes('count'))
  const {plugin,server,rawName}=tool,definition=binding.macroDefinition
  const key=JSON.stringify([plugin,server,rawName,definition])
  const items=[
    {kind:'folder',id:'from',name:'原目录',maxInstances:2,actionDefaults:{[key]:{count:1}}},
    {kind:'folder',id:'to',name:'目标目录',maxInstances:3,actionDefaults:{[key]:{count:2}}},
    {kind:'macro',id:'leaf',name:'待移动',parent:'from',steps:[
      {id:'key',kind:'tool',plugin,server,rawName,definition,inheritFields:['count'],args:{key:'F15',mode:'foreground',count:1}}]},
    {kind:'macro',id:'caller',name:'入口宏',actionDefaults:{[key]:{count:3}},steps:[{id:'invoke',kind:'call',macroId:'leaf',args:{},mode:'sync'}]}
  ]
  const original=path.join(home,'sample.png')
  items.push({kind:'macro',id:'pictures',name:'图片引用',steps:['a','b'].map(id=>({
    id,kind:'tool',plugin:'rmt-vision',server:'vision',rawName:'find_image',args:{template_path:original}
  }))})
  library.items.push(...items)
  await call('macro.put',{library,revision,created:items.map(m=>m.id),referenceVersion:2,operationId:crypto.randomUUID()})
  await app.close()
  app=null
  await open()
  const read=async()=>(await call('macro.open')).library.items.find(i=>i.id==='leaf')
  await click('[data-macro-id=leaf]+[data-role=macro-menu]')
  await click('[data-role=macro-move]')
  await page.eval('[...document.querySelectorAll("#macro-pop button")].find(b=>b.textContent.includes("目标目录")).click();true')
  await page.wait('document.querySelector("[data-role=macro-move-confirm]")')
  const preview=await page.eval('document.querySelector("#macro-pop").textContent')
  for(const text of ['入口宏','并发上限 2 → 3','count','1 → 2'])assert.ok(preview.includes(text),preview)
  assert.equal((await read()).parent,'from')
  await click('[data-role=macro-move-confirm]')
  await page.wait('!document.querySelector("#macro-pop[open]")')
  const moved=await read()
  assert.equal(moved.parent,'to')
  assert.equal(moved.steps[0].args.count,2)
  assert.deepEqual(moved.steps[0].inheritFields,['count'])
  console.log('通过：重启后移动宏，预览调用方、并发和继承值，确认前后分别读取服务数据')
  await click('[data-macro-id=caller]')
  await click('[data-node-id=invoke] [data-role=macro-expand]')
  await click('[data-role=call-expand-follow]')
  await page.wait('document.querySelector("#macro-pop")?.textContent.includes("2 → 3")')
  await click('[data-role=call-follow-confirm]')
  await click('[data-role=macro-save]')
  await page.wait('document.querySelector("[data-role=macro-save]").textContent.includes("已保存")')
  const caller=(await call('macro.open')).library.items.find(i=>i.id==='caller')
  assert.equal(caller.steps[0].args.count,3)
  assert.deepEqual(caller.steps[0].inheritFields,['count'])
  assert.equal((await read()).steps[0].args.count,2)
  console.log('通过：展开并跟随调用方设置，原子宏参数不变')
  await click('[data-role=macro-check-tools]')
  const png='iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII='
  await page.eval('[...document.querySelectorAll("#macro-pop details")].find(d=>d.textContent.includes("固定或更新图片版本")).open=true')
  await page.wait('document.querySelector("[data-role=macro-fixed-image]")')
  assert.ok(await page.eval('document.querySelector("[data-role=macro-fixed-image]").closest("details").textContent.includes("当前引用 0 张")'))
  await page.eval(`(()=>{
    const panel=document.querySelector('[data-role=macro-fixed-image]').closest('details')
    const transfer=new DataTransfer()
    transfer.items.add(new File([Uint8Array.from(atob('${png}'),c=>c.charCodeAt(0))],'sample.png',{type:'image/png'}))
    const input=panel.querySelector('input[type=file]')
    input.files=transfer.files
    panel.querySelector('input[type=checkbox]').click()
    input.dispatchEvent(new Event('change'))
    return true
  })()`)
  const pictures=async()=>(await call('macro.open')).library.items.find(i=>i.id==='pictures').steps.map(s=>s.args.template_path)
  assert.deepEqual(await pictures(),[original,original])
  await click('[data-role=macro-fixed-image]')
  await page.wait('!document.querySelector("#macro-pop[open]")')
  const [updated,other]=await pictures()
  assert.equal(other,original)
  const dir=macroExchange(home,'resources')
  assert.equal(path.dirname(path.dirname(updated)),dir)
  assert.equal(createHash('sha256').update(await readFile(updated)).digest('hex'),path.basename(path.dirname(updated)))
  console.log('通过：工作区只固定选中图片，文件摘要与版本一致，第二处仍跟随旧路径')
  const sub={kind:'macro',id:'sub',name:'随包子宏',parent:null,steps:[{kind:'return',id:'value',value:{$var:'参数.数量'}}],
    action:{enabled:true,inputs:[{name:'数量',type:'number',default:1}],presets:[{id:'stable',name:'常用',args:{数量:23}}]},
    triggers:[{id:'startup',kind:'startup',enabled:true,linkedPresetId:'stable',args:{}}]}
  const main={kind:'macro',id:'main',name:'随包调用',parent:null,steps:[
    {kind:'call',id:'invoke',macroId:'sub',mode:'sync',linkedPresetId:'stable',args:{},saveAs:'结果'},
    {kind:'return',id:'ret',value:{$var:'结果'}}]}
  const pack=exportPackage({items:[main,sub],root:'main'})
  await page.eval(`(()=>{
    const input=document.querySelector('[data-role=macro-bundle]')
    const transfer=new DataTransfer()
    transfer.items.add(new File([${JSON.stringify(JSON.stringify(pack))}],'link.macro.json',{type:'application/json'}))
    input.files=transfer.files
    input.dispatchEvent(new Event('change'))
    return true
  })()`)
  await click('[data-role=action-confirm]')
  await page.wait('!document.querySelector("#macro-pop[open]")')
  const book=await call('macro.open')
  const imported=book.library.items.find(m=>m.kind==='macro'&&m.name===main.name)
  const target=book.library.items.find(m=>m.name===sub.name)
  assert.equal(imported.steps[0].macroId,target.id)
  assert.equal(target.triggers[0].enabled,false)
  assert.equal(imported.steps[0].linkedPresetId,target.action.presets[0].id)
  assert.equal(target.triggers[0].linkedPresetId,target.action.presets[0].id)
  await page.eval(`import('./protocol.js').then(({runtimeEvents})=>{
    runtimeEvents.addEventListener('macro.done',({detail})=>{if(detail.id==='import-check')window.result=detail})
    return true
  })`)
  await call('macro.run',{id:'import-check',macroId:imported.id,revision:book.revision})
  const result=await page.wait('window.result')
  assert.equal(JSON.parse(result.returnValue),23)
  console.log('通过：导入后调用与关闭的触发器仍关联原预设，真实运行返回 23')
}catch(error){
  console.error(await page?.eval('document.querySelector("#macro-pop")?.textContent?.slice(0,500)').catch(()=>null))
  throw error
}finally{
  await app?.close()
  assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
  await rm(home,{recursive:true,force:true,maxRetries:8,retryDelay:200})
}
