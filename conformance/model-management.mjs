// Drive the unmodified workbench UI in the isolated test installation.
import assert from 'node:assert/strict'
import {setValue} from './windows.mjs'

export function modelManagement(app){
  const page=app.main
  const ui=expr=>page.eval(expr)
  const wait=expr=>page.wait(expr,{timeout:12500})
  const q=s=>'document.querySelector('+JSON.stringify(s)+')'
  const role=name=>'[data-role="'+name+'"]'
  const dialog=role('model-settings')+'[open] '
  const field=name=>dialog+'[data-field="'+name+'"]'
  const update=name=>role('updates-'+name)
  const row=name=>'[data-plugin="'+name+'"] '
  const click=async selector=>{
    const el=q(selector)
    await wait(el+'?.getClientRects().length&&!'+el+'.disabled&&!'+el+'.closest("[inert]")')
    await ui(el+'.click();true')
  }
  async function toggle(name,enabled){
    const catalog=await ui("import('./protocol.js').then(m=>m.request('tools.catalog',{}))")
    const plugin=catalog.plugins.find(p=>p.name===name)
    assert.ok(plugin,name+' absent')
    if(plugin.enabled===enabled)return
    await ui(`import('./plugin-runtime.js').then(async ({changePlugin,publishCatalog})=>{
      publishCatalog(await changePlugin(${JSON.stringify({name,stamp:plugin.stamp,enabled})}))
    })`)
  }
  async function choose(name,provider,deny=false,channel=''){
    await click(role('updates'))
    await click(row(name)+update('providers'))
    if(deny)app.denyNextReview('binding')
    await click((channel?'[data-channel="'+channel+'"] ':'')+'[data-candidate="'+provider+'"] '+update('bind'))
    await wait('!document.querySelector(".updates-body").inert&&document.querySelector(".updates-status").textContent.length')
    const message=await ui('document.querySelector(".updates-status").textContent')
    if(deny)assert.match(message,/未批准|取消/)
    else assert.ok(message.includes('已选择 '+provider),message)
    await click(update('close'))
  }
  async function bind(name,provider='rmt-model-service',channel=''){
    await toggle(name,false)
    await choose(name,provider,false,channel)
    await toggle(name,true)
  }
  async function open(){
    await click(role('updates'))
    await click(row('rmt-model-settings')+update('settings'))
    await wait('!!'+q(dialog+'.connections'))
  }
  async function close(){
    await click(dialog+role('close'))
    await wait('!'+q(dialog+'.connections'))
    await click(update('close'))
  }
  const action=name=>click(dialog+role(name))
  async function save({label='Local',base,model='sample',key,edit=false,images=false,tools=false}){
    await action(edit?'edit-connection':'add-connection')
    await wait('!!'+q(field('label')))
    // Simulate quick focus changes. A slow draw from an earlier input must
    // not overwrite another field before the last event has reached the UI.
    for(const [name,value] of Object.entries({label,base,model}))if(value)await setValue(page,field(name),value)
    await setValue(page,field('credential'),key?'replace':'none','change')
    if(key){
      await wait(q(field('key'))+'?.type==="password"&&!'+q(field('key'))+'.hidden')
      await setValue(page,field('key'),key)
    }
    for(const [name,value] of Object.entries({images,tools,primary:true})){
      if(await ui(q(field(name))+'.checked')!==value)await click(field(name))
    }
    for(const [name,value] of Object.entries({label,base,model}))if(value)assert.equal(await ui(q(field(name))+'.value'),value,name)
    await action('review-connection')
    await wait('!!'+q(dialog+role('commit-connection')))
    if(key)assert.ok(!JSON.stringify(await ui(q(dialog+'.connections')+'.outerHTML')).includes(key))
    await action('commit-connection')
    await wait(q(dialog+'.notice')+'?.textContent.includes("连接已保存")')
    await wait('!!'+q(dialog+role('edit-connection')))
  }
  return {q,ui,wait,role,field,dialog,click,action,save,toggle,choose,bind,open,close}
}
