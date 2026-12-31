import assert from 'node:assert/strict'
import {policySource,setValue} from './windows.mjs'
import {workspaceManagement} from './workspace-management.mjs'

const element=selector=>'document.querySelector('+JSON.stringify(selector)+')'
async function click(page,selector){
  const target=element(selector)
  await page.wait(target+'?.getClientRects().length && !'+target+'.disabled && !'+target+'.closest("[inert]")',{label:selector})
  await page.eval(target+'.click();true')
}

export async function macroWorkspace(app){
  const page=await app.main.workspace('rmt-macro')
  await page.wait(element('[data-role=macro-check-tools]')+'?.disabled===false')
  if(await page.eval('document.body.classList.contains("collapsed")'))await click(page,'[data-role=sidebar-toggle]')
  return page
}

export async function enableMacroPlugin(app,plugin,rawName){
  const state=`import('./protocol.js').then(async({request})=>{
    const {plugins,tools,toolsReady}=await request('tools.catalog')
    const item=plugins.find(p=>p.name===${JSON.stringify(plugin)})
    if(!item||toolsReady===false)return false
    return {enabled:item.enabled,bundled:item.bundled,
      available:tools.some(t=>t.plugin===item.name&&t.rawName===${JSON.stringify(rawName)})}
  })`
  assert.deepEqual(await app.main.wait(state),{enabled:false,bundled:false,available:false})
  await workspaceManagement(app).toggle(plugin,true)
  const ready=state+'.then(item=>item?.enabled&&item.available&&item)'
  assert.deepEqual(await app.main.wait(ready,{label:plugin+' / '+rawName}),{enabled:true,bundled:false,available:true})
}

// 工具名称由当前目录分配。只修改临时资料内指定插件的单项自动化策略。
export async function setMacroPolicy(app,page,plugin,rawName,mode){
  const source=await policySource(app.main)
  const matches=await app.main.eval(`import('./protocol.js').then(async({request})=>{
    const {tools}=await request('tools.catalog')
    return tools.filter(t=>t.plugin===${JSON.stringify(plugin)}&&t.rawName===${JSON.stringify(rawName)}
      &&t.policyScopes?.includes(${JSON.stringify(source)})).map(t=>t.name)
  })`)
  assert.equal(matches.length,1,plugin+' / '+rawName)
  await click(page,'[data-role=security]')
  await click(page,'.security button[data-tab="'+source+'"]')
  const selector='.security [data-role=tool-policy][data-source="'+source+'"][data-tool="'+matches[0]+'"]'
  const field=element(selector)
  await page.wait(field+'?.disabled===false')
  assert.equal(await setValue(page,selector,mode,'change'),mode)
  await page.wait(field+'?.disabled===false && '+field+'.value==='+JSON.stringify(mode))
  await click(page,'.security [data-role=security-done]')
  await page.wait('!document.querySelector(".security[open]")')
}

// 触发设置只展示依赖，实际修改必须在「安全与权限」里完成。
export async function checkTriggerSummary(page,expected){
  await click(page,'#macro-triggers .mt-permissions summary')
  const rows=await page.eval(`[...document.querySelectorAll('#macro-triggers .mt-policy')]
    .map(row=>[row.title,row.querySelector('small').textContent])`)
  assert.deepEqual(rows,expected)
}
