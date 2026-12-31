// Real browser plugin discovery, no browser launch, network access or tool calls.
// Only the disposable workbench process inherits the reduced PATH.
import assert from 'node:assert/strict'
import {copyFile,cp,mkdir,mkdtemp,readFile,rm} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,reviewShot,root} from '../helpers/windows.mjs'

const temp=await mkdtemp(path.join(os.tmpdir(),'rmt-plugin-runtime-'))
const home=path.join(temp,'home'),bin=path.join(temp,'bin'),port=9526
const source=path.join(root,'packs','browser')
const plugin='rmt-browser',row='#updates .update-row[data-plugin="'+plugin+'"]'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const button=name=>'[data-role="updates-'+name+'"]'
let app
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr,{timeout:30000})
const catalog=()=>ui("import('./protocol.js').then(({request})=>request('tools.catalog'))")
const text=()=>ui(el(row)+'.textContent')
async function click(selector){
  const target=el(selector)
  await wait(target+'?.getClientRects().length && !'+target+'.disabled && !'+target+'.closest("[inert]")')
  await ui(target+'.click();true')
}
async function toggle(enable){
  await click(row+' '+button(enable?'enable':'disable'))
  if(enable)await click(button('confirm'))
  await wait('!!'+el(row+' '+button(enable?'disable':'enable'))+' && !'+el('.updates-body')+'.inert')
}
try{
  assert.ok(Number(process.versions.node.split('.')[0])>=22)
  assert.equal((await getTargets(port)).length,0,'test port occupied')
  await mkdir(bin)
  await readFile(path.join(source,'node_modules','playwright-core','package.json'))
  await cp(source,path.join(home,'plugins',plugin),{recursive:true})
  const saved=process.env.PATH
  try{
    process.env.PATH=bin
    app=await launch({home,port})
  }finally{process.env.PATH=saved}
  await click('[data-role="updates"]')
  await wait('!!'+el(row+' '+button('enable')))
  assert.match(await text(),/需要 Node\.js >=22.*未找到 Node\.js/)
  await toggle(true)
  assert.match(await text(),/已启用.*未找到 Node\.js.*服务未启动/)
  await reviewShot(app,'15-runtime')
  const before=await catalog()
  const disabled=before.plugins.find(p=>p.name===plugin)
  assert.ok(disabled.enabled&&disabled.compatible)
  assert.equal(disabled.runtime.node.status,'missing')
  assert.ok(!before.servers.some(s=>s.id==='rmt-browser/browser'))
  assert.ok(!before.tools.some(t=>t.plugin===plugin))
  console.log('PASS missing Node.js is visible beside the enabled plugin without starting MCP')

  // Install into a directory already on the private PATH, without touching the
  // system PATH or changing the manifest, plugin directory or trust record.
  const prefs=path.join(home,'plugins.enabled.json')
  const trust=await readFile(prefs,'utf8')
  await copyFile(process.execPath,path.join(bin,'node.exe'))
  await click(row+' '+button('recheck'))
  await wait(el(row)+'?.textContent.includes("服务已就绪，按需启动") && !'+el('.updates-body')+'.inert')
  assert.ok((await text()).includes('已检测到 '+process.versions.node))
  assert.equal(await readFile(prefs,'utf8'),trust)
  const after=await catalog()
  assert.equal(after.plugins.find(p=>p.name===plugin).stamp,disabled.stamp)
  assert.ok(after.servers.some(s=>s.id==='rmt-browser/browser'&&s.online&&s.instance==='isolated'))
  assert.ok(after.tools.some(t=>t.plugin===plugin&&t.rawName==='browser_open'))
  await toggle(false)
  assert.ok(!(await catalog()).tools.some(t=>t.plugin===plugin))
  await toggle(true)
  assert.match(await text(),/已启用.*服务已就绪，按需启动/)
  console.log('PASS recheck restores the browser service with unchanged trust; normal re-enable succeeds')
}finally{
  await app?.close()
  await rm(temp,{recursive:true,force:true,maxRetries:5,retryDelay:200})
}
