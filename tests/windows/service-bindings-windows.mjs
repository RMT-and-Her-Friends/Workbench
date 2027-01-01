// Public frontend and service SDKs, real installed packages and native review
// transport. Only the isolated test desktop may decide these prompts.
import assert from 'node:assert/strict'
import {existsSync} from 'node:fs'
import {copyFile,mkdir,mkdtemp,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,root} from '../helpers/windows.mjs'
import {installChannels,checkChannels} from '../helpers/service-channels.mjs'
import {installIndicator,checkIndicator} from '../helpers/task-indicator.mjs'

const home=await mkdtemp(path.join(os.tmpdir(),'rmt-bindings-'))
const port=9427
const reference={publisher:'sample.lab',contractId:'meter'}
const requires={capabilities:['services.bindings.v1']}
let app
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr,{timeout:15000})
const rpc=(method,params={})=>ui("import('./protocol.js').then(m=>m.request("+JSON.stringify(method)+","+JSON.stringify(params)+"))")
const el=s=>'document.querySelector('+JSON.stringify(s)+')'
const role=name=>'[data-role="'+name+'"]'
const readButton=side=>el(role('meter-'+side))
const idle='!document.querySelector(".updates-body").inert'
async function click(selector){
  const node=el(selector)
  await wait(node+'?.getClientRects().length && !'+node+'.disabled && !'+node+'.closest("[inert]")')
  await ui(node+'.click();true')
}
async function install(name,extension,source,window){
  const dir=path.join(home,'plugins','meter-'+name)
  await mkdir(dir,{recursive:true})
  const doc={$schema:'https://agent-plugins.org/schemas/1.1.0/plugin.schema.json',name:'meter-'+name,
    version:'1.0.0',extensions:{'local.rmt.workbench':extension}}
  await writeFile(path.join(dir,'plugin.json'),JSON.stringify(doc))
  if(extension.runtimeService)await copyFile(path.join(root,'sdk','service.mjs'),path.join(dir,'service.mjs'))
  if(window)await writeFile(path.join(dir,'window.html'),window)
  await writeFile(path.join(dir,extension.runtimeService?'server.mjs':'main.js'),source)
}
async function setup(){
  for(const [site,version] of [['north',1],['south',1],['east',2],['other',1]]){
    const prepared={requires:['meter.publish'],params:{type:'object'},result:{type:'object'}}
    await install(site,{requires:{capabilities:[...requires.capabilities,'services.prepared.v1'],runtime:{node:'>=22'}},runtimeService:{
      api:1,script:'server.mjs',provides:{meter:version},taskSource:'meter',
      contract:{...reference,publisher:site==='other'?'second.lab':reference.publisher,requires:['meter.read'],toolSets:{browse:'interactive'},
        operations:{read:{params:{type:'object'},result:{type:'string'}},save:{write:true},
          preview:prepared,publish:{...prepared,approval:{kind:'prepared',from:'preview',notice:'发布所选读数'},
            params:{type:'object',properties:{ticket:{type:'string'}},required:['ticket'],maxProperties:1},result:{type:'integer'}}},
          events:{sample:{type:'string'}}}
    }},`import {serve} from './service.mjs'
      import {randomUUID} from 'node:crypto'
      let serial=0,changes=0
      await serve('meter',${version},ctx=>{
        ctx.register('preview',p=>({review:{ticket:randomUUID(),summary:p.invalid?[]:['测点 ${site}','读数 15']}}))
        ctx.register('publish',()=>++changes)
        ctx.register('save',()=>process.exit(19))
        ctx.register('read',()=>{
          const result='${site}-'+(++serial)
          ctx.emit('sample',result)
          return result
        })
      })`)
  }
  const dashboard={publisher:'sample.lab',contractId:'dashboard'}
  await install('relay',{requires:{runtime:{node:'>=22'},capabilities:['services.bindings.v1','services.clients.v1']},
    runtimeService:{api:1,script:'server.mjs',provides:{display:1},
      links:{meter:{...reference,version:1,permissions:['meter.read'],operations:['read']}},
      contract:{...dashboard,requires:['display.read'],operations:{show:{params:{type:'object'},result:{type:'string'}}}}
    }},`import {serve} from './service.mjs'
      await serve('display',1,ctx=>ctx.register('show',async (_,{services})=>{
        const selected=await services.discover('meter',1)
        return selected?selected.plugin+' / '+await selected.call('read',{}):'unbound'
      }))`)
  await install('gauge',{requires,frontend:{api:1,permissions:[],views:['titlebar'],
    requiresServices:{display:1},serviceContracts:{display:dashboard},servicePermissions:{display:['display.read']}}},`
    export async function activate(ctx){
      const api=await ctx.services.discover('display',1)
      const read=ctx.views.h('button','','Read relay')
      read.dataset.role='meter-gauge'
      read.onclick=async()=>{read.textContent=await api.call('show',{})}
      ctx.views.mount('titlebar',read)
    }`)
  for(const side of ['left','right']){
    await install(side,{requires,frontend:{api:1,permissions:['tools.catalog'],views:['titlebar'],
      requiresServices:{meter:1},serviceContracts:{meter:reference},
      servicePermissions:{meter:['meter.read',...side==='left'?['meter.publish']:[]]},requiredOperations:{meter:['read']}}},`
      export async function activate(ctx){
        const service=await ctx.services.discover('meter',1)
        const button=ctx.views.h('button','','Read')
        button.dataset.role='meter-${side}'
        const origin=service.publisher+' / '+service.contractId+' / '+service.providerName
        button.title=origin
        if(Object.isFrozen(service.toolSources))button.dataset.field=service.toolSources.interactive
        let events=0
        await service.on('sample',value=>{
          button.dataset.events=String(++events)
          button.title=origin+' · '+value
        })
        button.onclick=async()=>{button.textContent=await service.call('read',{})}
        ctx.views.mount('titlebar',button)
        const test=ctx.views.h('button','','Disconnect')
        test.dataset.role='disconnect-${side}'
        test.onclick=async()=>{
          try{await service.call('save',{})}catch(error){test.textContent=error.code}
        }
        ctx.views.mount('titlebar',test)
        if(service.supports('publish')){
          let last
          const submit=ctx.views.h('button','','Publish')
          submit.dataset.role='publish-reading'
          submit.onclick=async()=>{
            const attempt=async p=>{try{return await service.call('publish',p)}catch{return 'refused'}}
            const {review:{ticket}}=await service.call('preview',{})
            const {review:bad}=await service.call('preview',{invalid:true})
            const tests=[await attempt({ticket:bad.ticket}),await attempt({ticket,extra:'forged'})]
            if(last)tests.push(await attempt({ticket:last}))
            tests.push(await attempt({ticket}),await attempt({ticket}))
            last=ticket
            submit.textContent=tests.join('/')
          }
          ctx.views.mount('titlebar',submit)
        }
      }`)
  }
}
async function toggle(short,enabled){
  const name=short.startsWith('rmt-')?short:'meter-'+short
  const stamp=(await rpc('tools.catalog')).plugins.find(p=>p.name===name).stamp
  await ui(`import('./plugin-runtime.js').then(async ({changePlugin,publishCatalog})=>{
    try{publishCatalog(await changePlugin(${JSON.stringify({name,stamp,enabled})}))}
    catch(e){throw new Error(${JSON.stringify(name)}+' '+(e.detail||e.message))}
  })`)
}
async function choose(side,site,deny=false){
  await click(role('updates'))
  await click('[data-plugin="meter-'+side+'"] '+role('updates-providers'))
  const options=await ui('[...document.querySelectorAll("[data-candidate]")].map(p=>p.dataset.candidate).sort()')
  assert.deepEqual(options,side==='gauge'?['meter-relay']:['meter-north','meter-south'])
  if(side==='relay'){
    const scope=await ui('document.querySelector("[data-channel=display]").textContent')
    assert.match(scope,/display.*meter.*meter\.read/)
  }
  if(deny)app.denyNextReview('binding')
  await click(site?'[data-candidate="meter-'+site+'"] '+role('updates-bind'):role('updates-unbind'))
  await wait(idle+' && document.querySelector(".updates-status").textContent.length')
  const status=await ui('document.querySelector(".updates-status").textContent')
  if(deny)assert.match(status,/未批准|取消/)
  else {
    assert.ok(status.includes(site?'已选择 meter-'+site:'已解除选择'),status)
    assert.ok(status.includes('停用'))
  }
  await click(role('updates-close'))
}
async function read(side,expected,count){
  const btn=readButton(side)
  await wait(btn+'?.title')
  const origin='sample.lab / meter / meter-'+expected.split('-')[0]
  assert.equal((await ui(btn+'.title')).split(' · ')[0],origin)
  const target='meter-'+expected.split('-')[0]
  const sources=(await rpc('tools.catalog')).policyDomains.filter(d=>d.caller===target&&d.set==='interactive')
  assert.equal(sources.length,1)
  assert.equal(sources[0].endpoint.service,'meter')
  assert.equal(sources[0].endpoint.publisher,reference.publisher)
  assert.equal(await ui(btn+'.dataset.field'),sources[0].id)
  await click(role('meter-'+side))
  await wait(btn+'?.textContent==='+JSON.stringify(expected))
  await wait(btn+'?.title==='+JSON.stringify(origin+' · '+expected))
  assert.equal(Number(await ui(btn+'.dataset.events')),count)
  return ui(btn+'.textContent')
}

async function checkSharedDependency(){
  // The disabled relay still selects south. Its matching contract alone
  // must not keep north in use once both actual consumers are gone.
  for(const side of ['left','right'])await choose(side,'north')
  for(const side of ['left','right'])await toggle(side,true)
  await wait(readButton('right')+'?.title')
  const packages=async()=>Object.fromEntries((await rpc('updates.status')).plugins.map(p=>[p.name,p]))
  const instance=async()=>(await rpc('services.list')).find(s=>s.plugin==='meter-north')?.health.instance
  const before=await packages()
  const stamps=Object.fromEntries(['meter-left','meter-right','meter-north'].map(name=>[name,before[name].stamp]))
  for(const name of ['meter-left','meter-right','meter-relay']){
    const binding=before[name].serviceRequirements.find(n=>n.service==='meter').selected
    const provider=name==='meter-relay'?'meter-south':'meter-north'
    assert.equal(binding.plugin,provider)
    assert.equal(binding.stamp,before[provider].stamp)
  }
  const results=[await read('left','north-1',1),await read('right','north-2',2)]
  const connection=await instance()
  assert.ok(connection)
  const retained=async()=>{
    const current=await packages()
    assert.equal(current['meter-north'].stamp,stamps['meter-north'])
    assert.equal(current['meter-north'].enabled,true)
    assert.ok(existsSync(path.join(home,'plugins','meter-north','server.mjs')))
    assert.equal(await instance(),connection)
    return current
  }
  const remove=async(side,last)=>{
    await click(role('updates'))
    await click('[data-plugin="meter-'+side+'"] '+role('updates-remove'))
    const summary=el(role('updates-dependency-summary'))
    await wait(summary+'?.getClientRects().length')
    const text=await ui(summary+'.textContent')
    assert.match(text,/meter-north/)
    assert.match(text,last?/闲置/:/meter-right/)
    assert.doesNotMatch(text,/meter-relay/)
    await click(role('updates-confirm'))
    const keep=role('updates-keep-dependencies')
    if(last){
      await wait(idle+'&&'+el(keep)+'?.getClientRects().length')
      await retained()
      await click(keep)
    }
    await wait(idle+'&&!!'+el('[data-plugin="meter-north"]')+'&&!'+el('[data-plugin="meter-'+side+'"]'))
    assert.equal(await ui('!!'+el(keep)),false)
    const current=await retained()
    assert.ok(!current['meter-'+side])
    await click(role('updates-close'))
  }
  await toggle('left',false)
  await wait('!'+readButton('left'))
  results.push(await read('right','north-3',3))
  await remove('left',false)
  results.push(await read('right','north-4',4))
  await toggle('right',false)
  await remove('right',true)
  console.log('PASS shared meter-north 1.0.0 survives consumer disable, removal and explicit retention after last removal',
    {stamps,connection,results})
}

try{
  assert.equal((await getTargets(port)).length,0)
  await setup()
  await installChannels(install)
  await installIndicator(install)
  app=await launch({home,port})
  assert.ok(app.denyNextReview)
  await click('.workspace-tabs button')
  for(const name of ['north','south','east','other'])await toggle(name,true)
  await choose('left','north',true)
  assert.ok(!existsSync(path.join(home,'service-bindings.json')))
  await choose('left','north')
  await choose('right','south')
  for(const side of ['left','right'])await toggle(side,true)
  await read('left','north-1',1)
  await read('right','south-1',1)
  const publish=role('publish-reading')
  app.denyNextReview('prepared')
  await click(publish)
  await wait(el(publish)+'.textContent==="refused/refused/refused/refused"')
  await click(publish)
  await wait(el(publish)+'.textContent==="refused/refused/refused/1/refused"')
  const proofs=app.reviews.filter(r=>r.kind==='prepared')
  assert.equal(proofs.length,2)
  assert.ok(proofs.every(r=>!r.text.includes('forged')&&!/[a-f0-9]{8}-[a-f0-9]{4}-4/.test(r.text)))
  console.log('PASS only the checked page proposal reaches native review, rejection and replay never publish')
  assert.equal(await ui(readButton('left')+'.dataset.events'),'1')
  await rpc('plugins.refresh')
  await read('right','south-2',2)
  await toggle('north',false)
  await wait('!'+readButton('left'))
  await read('right','south-3',3)
  assert.equal(await ui('!!'+readButton('left')),false)
  console.log('PASS distinct public SDK clients, denied selection, two contracts and two majors, no policy, event or lifecycle crossover')
  await toggle('north',true)
  await read('left','north-1',1)
  await click(role('disconnect-left'))
  await wait(el(role('disconnect-left'))+'?.textContent==="writeUnknown"')
  await toggle('left',false)
  await toggle('north',false)
  await toggle('north',true)
  const status=(await rpc('services.list')).find(p=>p.plugin==='meter-north').health
  assert.equal(status.phase,'dormant')
  assert.equal(status.unknownWrites,1)
  await click(role('updates'))
  const row=site=>el('.updates-body .update-row[data-plugin="meter-'+site+'"]')
  const warning=site=>ui(row(site)+'.textContent')
  await wait(idle+' && '+row('north')+'?.getClientRects().length')
  assert.match(await warning('north'),/1 个写入待核对/)
  assert.doesNotMatch(await warning('south'),/写入待核对/)
  await click('[data-plugin="meter-south"] '+role('updates-recover'))
  await wait(el(role('updates-confirm'))+'?.getClientRects().length')
  const heading=await ui('document.querySelector(".updates-body > strong").textContent')
  assert.match(heading,/meter-south/)
  assert.match(heading,/meter v1/)
  await click(role('updates-back'))
  await click(role('updates-close'))
  console.log('PASS dormant write warning survives disabled instance, same-name recovery identifies the selected package')
  await choose('left','south')
  await toggle('left',true)
  await read('left','south-4',1)
  await wait(readButton('right')+'?.title.endsWith(" · south-4")')
  await toggle('left',false)
  await choose('left',null)
  await toggle('left',true)
  await read('right','south-5',5)
  assert.equal(await ui('!!'+readButton('left')),false)
  assert.equal(app.reviews.filter(r=>r.kind==='binding').length,5)
  console.log('PASS explicit switch, shared provider event, cleared selection stays empty while the peer remains live')
  await toggle('right',false)
  await toggle('left',false)
  await choose('relay','north',true)
  await toggle('relay',true)
  await choose('gauge','relay')
  await toggle('gauge',true)
  await click(role('meter-gauge'))
  await wait(readButton('gauge')+'?.textContent==="unbound"')
  await toggle('gauge',false)
  await toggle('relay',false)
  await choose('relay','south')
  await toggle('relay',true)
  await toggle('gauge',true)
  await click(role('meter-gauge'))
  await wait(readButton('gauge')+'?.textContent.startsWith("meter-south / south-")')
  console.log('PASS pure service selection shows channel and permissions, native refusal, then independent service dispatch')
  await toggle('gauge',false)
  await toggle('relay',false)
  await checkSharedDependency()
  await checkIndicator({ui,port,rpc,toggle,click,role,el,wait,idle})
  await checkChannels({home,app,ui,rpc,toggle,role,el,click,wait,idle})
}catch(error){
  if(app)console.error(app.reviews.slice(-2),await ui('document.querySelector("#updates")?.innerText?.slice(0,370)').catch(()=>null))
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-bindings-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
