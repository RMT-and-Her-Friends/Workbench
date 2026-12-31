// Same service, writer and manifests as the headless test. Here the two
// callers run inside real isolated frames and only use the public frontend SDK.
import {fixtureData} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {access,copyFile,mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,root} from '../helpers/windows.mjs'
import {installWriter} from '../fixtures/writer-package.mjs'

const home=await mkdtemp(path.join(os.tmpdir(),'rmt-delegation-'))
const port=9418
const fixtures=path.join(root,'tests','fixtures')
const manifest=JSON.parse(await readFile(path.join(fixtures,'delegation.json'),'utf8'))
const native=process.argv.includes('--native')
if(native){
  delete manifest.relay.runtimeService.script
  delete manifest.relay.requires.runtime
  manifest.relay.runtimeService.executable='bin/relay.exe'
}
const schema='https://agent-plugins.org/schemas/1.1.0/'
const rows=()=>path.join(fixtureData(home,'writer'),'rows')
let app
const ui=code=>app.main.eval(code)
const wait=code=>app.main.wait(code,{timeout:13000})
const button=id=>'document.querySelector(\'[data-role="send-'+id+'"]\')'
const rpc=(method,params={})=>ui("import('./protocol.js').then(m=>m.request("+JSON.stringify(method)+","+JSON.stringify(params)+"))")

async function prepare(name,extension){
  if(name==='writer')return installWriter(home,extension)
  const dir=path.join(home,'plugins',name)
  await mkdir(dir,{recursive:true})
  const doc={$schema:schema+'plugin.schema.json',name,version:'1.0.0',extensions:{'local.rmt.workbench':extension}}
  await writeFile(path.join(dir,'plugin.json'),JSON.stringify(doc))
  if(name==='relay'&&native){
    await mkdir(path.join(dir,'bin'))
    const source=path.join(process.env.CARGO_TARGET_DIR,'debug','examples','delegated_relay.exe')
    await copyFile(source,path.join(dir,'bin','relay.exe'))
  }else if(name==='relay'){
    await copyFile(path.join(fixtures,'delegation.mjs'),path.join(dir,'server.mjs'))
    await copyFile(path.join(root,'sdk','service.mjs'),path.join(dir,'service.mjs'))
  }else{
    await writeFile(path.join(dir,'main.js'),`export async function activate(ctx){
      const handle=await ctx.services.discover('relay',1)
      const send=ctx.views.h('button','','测试委托')
      send.dataset.role='send-${name}'
      send.title=handle.supports('save')?'可申请':'无权限'
      let finished=0
      send.onclick=async()=>{
        try {
          const result=await handle.call('save',{text:'${name}'})
          send.textContent=JSON.stringify(result)
        }catch{
          send.textContent='blocked'
        }finally{send.dataset.events=String(++finished)}
      }
      ctx.views.mount('titlebar',send)
    }`)
  }
}

async function install(name,extension){
  await prepare(name,extension)
  const catalog=await rpc('plugins.refresh')
  const plugin=catalog.plugins.find(p=>p.name===name)
  assert.ok(plugin,JSON.stringify(catalog.pluginWarnings))
  await rpc('plugins.setEnabled',{name,stamp:plugin.stamp,enabled:true})
}

async function send(name,allowed){
  const b=button(name)
  await wait(b+'?.title')
  assert.equal(await ui(b+'.title'),allowed?'可申请':'无权限')
  const before=Number(await ui(b+'.dataset.events||0'))
  await ui(b+'.click();true')
  await wait('Number('+b+'?.dataset.events)==='+String(before+1))
  return ui(b+'.textContent')
}

try{
  assert.equal((await getTargets(port)).length,0)
  app=await launch({home,port})
  assert.ok(app.denyNextReview,'requires the isolated review fixture')
  for(const [name,settings] of Object.entries(manifest))await install(name,settings)
  for(const name of ['client-a','client-b']){
    await wait('!!'+button(name))
    assert.equal(await ui(`(()=>{const f=document.querySelector('iframe[title="${name}"]')
      return f?.getAttribute('sandbox')==='allow-scripts'&&f.contentDocument===null})()`),true)
  }
  const approvals=()=>app.reviews.filter(item=>item.kind==='delegation')
  assert.equal(await send('client-b',false),'blocked')
  assert.equal(approvals().length,0)
  app.denyNextReview('delegation')
  assert.equal(await send('client-a',true),'blocked')
  assert.equal(approvals().length,1)
  await assert.rejects(access(rows()),{code:'ENOENT'})
  assert.deepEqual(JSON.parse(await send('client-a',true)),{artifact:'stored:client-a'})
  assert.equal(approvals().length,2)
  assert.equal(await send('client-b',false),'blocked')
  assert.equal(approvals().length,2)
  assert.equal(await readFile(rows(),'utf8'),'client-a\n')
  assert.ok(!JSON.stringify(approvals()).includes('private-ticket'))
  console.log('PASS',native?'Rust':'JavaScript','relay, two isolated SDK consumers, one approved write, artifact only, no borrowed approval')
} catch(error){
  if(app)console.error(app.reviews,await ui('document.body.innerText.slice(-600)').catch(()=>null))
  throw error
} finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    await rm(home,{recursive:true,force:true,maxRetries:8,retryDelay:200})
  }
}
