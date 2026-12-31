// 真实工作区、服务与临时资料，只编辑不执行输入步骤。
import assert from 'node:assert/strict'
import {mkdtemp,rm,writeFile,mkdir,copyFile,readFile} from 'node:fs/promises'
import {createServer} from 'node:net'
import os from 'node:os'
import path from 'node:path'
import {workspaceManagement} from './workspace-management.mjs'
import {launch,setValue} from './windows.mjs'
import {fixtureData,macroFile} from './plugin-data.mjs'
import {createHash} from 'node:crypto'

assert.ok(process.env.RMT_ARCHITECTURE_DESKTOP&&process.env.RMT_TEST_DISTRIBUTION==='1')
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-archive-'))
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
  const plugin=path.join(home,'plugins','probe')
  const schema='https://agent-plugins.org/schemas/1.1.0/'
  await mkdir(plugin,{recursive:true})
  await copyFile('conformance/fixtures/record.mjs',path.join(plugin,'record.mjs'))
  const toolMetadata={'local.rmt.actions.v1':{
    'worker/observe':{macro:true,recording:{mode:'events',interval:500}},
    'worker/apply':{macro:true}
  }}
  await writeFile(path.join(plugin,'plugin.json'),JSON.stringify({$schema:schema+'plugin.schema.json',name:'probe',version:'1.0.0',
    extensions:{'local.rmt.workbench':{toolMetadata}}}))
  await writeFile(path.join(plugin,'mcp.json'),JSON.stringify({$schema:schema+'mcp.schema.json',
    mcpServers:{worker:{type:'stdio',command:'node',args:['${PLUGIN_ROOT}/record.mjs']}}}))
  await open()
  const list=()=>call('macro.recordingDrafts')
  assert.deepEqual((await list()).items,[])
  const draft={events:[{event:{name:'press_key',key:'F15'},selected:true,variants:[],gapMs:0}],warnings:[]}
  const data=JSON.stringify({version:1,nonce:crypto.randomUUID(),draft})
  const id=createHash('sha256').update(data).digest('hex')
  await writeFile(macroFile(home,'..','recording-drafts',id+'.json'),data,{flag:'wx'})
  await app.close()
  app=null
  await open()
  const result=await list()
  assert.equal(result.items[0].id,id)
  assert.ok(!JSON.stringify(result).includes('F15'))
  const prepare=async(action,key=id)=>({ticket:(await call('macro.prepareRecordingDraft',{action,id:key})).review.ticket})
  const commit=ticket=>call('macro.commitRecordingDraft',ticket)
  const approve=(label,key=id,size=Buffer.byteLength(data))=>{
    app.expectDraft(['确认本次操作？','请求插件　rmt-macro','服务　macro.commitRecordingDraft','服务插件　rmt-macro-service',
      '请核对本次录制草稿操作。内容可能包含敏感信息。',label,'草稿 '+key+' · '+size+' 字节',
      '可能包含按键、文字、窗口标识、插件事件及画面。不会启动采集或执行步骤。','','如果没有主动核对本次请求，请选择取消。'].join('\n'))
  }
  await assert.rejects(commit(await prepare('remove')))
  assert.equal((await list()).items.length,1)
  const ticket=await prepare('read')
  approve('将录制内容交给本次请求的工作区预览')
  assert.deepEqual((await commit(ticket)).draft,draft)
  await assert.rejects(commit(ticket))
  assert.equal(app.reviews.filter(r=>r.kind==='prepared').length,2)
  console.log('通过：重启后只列元数据，拒绝删除后仍可确认读取，读票据不可重放')
  await click('[data-role=home-macro-new]')
  await click('[data-role=macro-record]')
  await click('[data-role=record-list]')
  approve('将录制内容交给本次请求的工作区预览')
  await click('[data-role=record-read]')
  await page.wait('document.querySelector("#macro-record.mr-preview pre")?.textContent.includes("F15")')
  assert.equal(await page.eval('document.querySelector("[data-role=record-selected]").checked'),false)
  await click('[data-role=record-discard]')
  await click('[data-role=record-confirm-discard]')
  assert.equal((await list()).items.length,1)
  console.log('通过：工作区恢复预览未勾选，关闭未删除原件')
  approve('永久删除这份本机草稿，不影响已插入的步骤')
  await commit(await prepare('remove'))
  assert.deepEqual((await list()).items,[])
  console.log('通过：确认后仅删除指定草稿')
  await workspaceManagement(app).toggle('probe',true)
  page=await app.main.workspace('rmt-macro')
  await click('[data-role=home-macro-new]')
  await click('[data-role=macro-record]')
  await click('[data-role=record-none]')
  await setValue(page,'[data-role=record-window]','desktop')
  await click('[data-role=record-source]')
  assert.deepEqual(await page.eval('[...document.querySelectorAll("#macro-record input:checked")].map(e=>e.dataset.role)'),['record-source'])
  await click('[data-role=record-start]')
  await page.wait('parseInt(document.querySelector("[data-role=record-count]")?.textContent)===1')
  await click('[data-role=record-stop]')
  await page.wait('document.querySelector("#macro-record.mr-preview pre")?.textContent.includes("new")')
  assert.equal(await page.eval('document.querySelector("[data-role=record-selected]").checked'),false)
  await click('[data-role=record-save-draft]')
  await page.wait('document.querySelector("#macro-record .mt-error")?.textContent.includes("未确认保存")')
  assert.deepEqual((await list()).items,[])
  const summary=app.reviews.filter(r=>r.kind==='prepared').at(-1).text.replaceAll('\r\n','\n')
  const saved=/\n草稿 ([a-f0-9]{64}) · (\d+) 字节\n/.exec(summary)
  assert.ok(saved&&Number(saved[2])<4096)
  approve('在本机宏服务私有目录保存原始录制，直到手动删除',saved[1],Number(saved[2]))
  await click('[data-role=record-save-draft]')
  await page.wait('document.querySelector("#macro-record").textContent.includes("已保存本机草稿")')
  assert.deepEqual((await list()).items.map(i=>i.id),[saved[1]])
  await click('[data-role=record-discard]')
  await click('[data-role=record-confirm-discard]')
  const calls=(await readFile(path.join(fixtureData(home,'probe'),'calls.jsonl'),'utf8')).trim().split('\n').map(s=>JSON.parse(s))
  assert.ok(calls.length>=2&&calls.every(c=>c.name==='observe'&&Object.keys(c.arguments).join()==='cursor'))
  await app.close()
  app=null
  await open()
  approve('将录制内容交给本次请求的工作区预览',saved[1],Number(saved[2]))
  const restored=await commit(await prepare('read',saved[1]))
  assert.deepEqual(restored.draft.events[0].event.args,{id:'new'})
  assert.equal(restored.draft.events[0].event.source,'observe')
  assert.equal(restored.draft.events[0].selected,false)
  console.log('通过：只订阅独立插件事件，拒绝保存无写入，确认后重启可取回，未调用回放动作')
}catch(error){
  console.error(await page?.eval('document.querySelector("#macro-record")?.innerText').catch(()=>null))
  console.error(app?.reviews.filter(r=>r.kind==='prepared').at(-1))
  throw error
}finally{
  await app?.close()
  assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
  await rm(home,{recursive:true,force:true,maxRetries:8,retryDelay:200})
}
