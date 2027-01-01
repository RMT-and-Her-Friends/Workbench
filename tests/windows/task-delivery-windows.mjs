// Only the test driver uses repository helpers. The author works from the
// unpacked kit. Each recipient gets a separate copy of the staged binaries.
import assert from 'node:assert/strict'
import {execFileSync,spawn} from 'node:child_process'
import {createHash} from 'node:crypto'
import {once} from 'node:events'
import {copyFileSync,existsSync,mkdirSync,mkdtempSync,readdirSync,readFileSync,rmSync,writeFileSync} from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import {createInterface} from 'node:readline'
import {launch,until} from '../helpers/windows.mjs'

assert.match(process.env.RMT_ARCHITECTURE_DESKTOP||'',/^RmtArchitecture-/)
assert.equal(process.env.RMT_REVIEW_FIXTURES,'1')
const archive=path.resolve('dist/rmt-plugin-kit-1.5.0-windows.zip')
assert.ok(existsSync(archive),'请先运行 npm run package:plugin-trial')
const source=path.dirname(process.env.RMT_WORKBENCH_EXE)
const base=mkdtempSync(path.join(os.tmpdir(),'rmt-delivery-'))
const control=path.join(base,'daily'),kit=path.join(base,'kit'),project=path.join(base,'meter')
const cli=path.join(kit,'rmt.mjs'),zip=path.join(project,'task-meter-1.0.1.zip')
const demo=path.join(base,'task-demo.zip')
const digest=file=>createHash('sha256').update(readFileSync(file)).digest('hex')
const snapshot=()=>readdirSync(control,{recursive:true,withFileTypes:true}).filter(e=>e.isFile()).map(e=>{
  const file=path.join(e.parentPath,e.name)
  return [path.relative(control,file),digest(file)]
}).sort()
const env=Object.fromEntries(Object.entries(process.env).filter(([k])=>
  /^(SystemRoot|WINDIR|TEMP|TMP|PATH|ProgramFiles(\(x86\))?|SystemDrive|LOCALAPPDATA|APPDATA|USERPROFILE)$/i.test(k)))
env.RMT_WORKBENCH_HOME=control
const opts={cwd:base,env,encoding:'utf8',windowsHide:true}
const run=(...args)=>execFileSync(process.execPath,[cli,...args],opts)
const evidence={windows:os.release(),node:process.version,kit:digest(archive),trials:[],installs:[],counts:[]}
const builtin=process.env.RMT_TEST_SUITE==='agent-delivery'
const title=builtin?'任务计数':'交付验收计数'
async function trial(input,modify,version='1.0.1'){
  const child=spawn(process.execPath,[cli,'--json','trial',input],{...opts,stdio:['pipe','pipe','inherit']})
  const exited=once(child,'exit')
  const lines=createInterface({input:child.stdout})[Symbol.asyncIterator]()
  const timer=setTimeout(()=>child.stdin.end('q\n'),45000)
  async function verify(version){
    const report=JSON.parse((await lines.next()).value)
    assert.equal(report.status,'activated')
    assert.deepEqual(report.plugins,[{name:'task-meter',version,loaded:true,activated:true,subscriptions:1}])
    assert.deepEqual(report.calls,[{plugin:'task-meter',method:'tasks.subscribe',status:'succeeded'}])
    assert.equal(report.visible,1)
    assert.equal(report.mounts,1)
    assert.ok(report.session&&!evidence.trials.some(t=>t.session===report.session||t.attemptId===report.attemptId))
    evidence.trials.push({input:path.basename(input),...report})
    console.log('PASS trial',input,report.session)
  }
  try{
    if(modify){
      await verify('1.0.0')
      modify()
      child.stdin.write('\n')
    }
    await verify(version)
  }finally{
    clearTimeout(timer)
    child.stdin.end('q\n')
    assert.equal((await exited)[0],0)
  }
  for(const t of evidence.trials)assert.ok(!existsSync(path.join(os.tmpdir(),t.session)))
}

const role=id=>'[data-role="'+id+'"]'
const q=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const row=name=>'.update-row[data-plugin="'+name+'"] '
const meters='[...document.querySelectorAll("header button[data-view-scope]")].filter(b=>b.textContent.startsWith("进行中 "))'
async function receive(label,port,withTasks){
  const dir=path.join(base,label),home=path.join(dir,'profile')
  mkdirSync(path.join(dir,'plugins'),{recursive:true})
  mkdirSync(home)
  const files=['rmt-workbench.exe','vcruntime140.dll','vcruntime140_1.dll','plugins/rmt-workbench-ui.zip']
  if(withTasks)files.push('plugins/rmt-task-center.zip')
  for(const file of files)copyFileSync(path.join(source,file),path.join(dir,file))
  const executable=path.join(dir,'rmt-workbench.exe')
  const record={label,host:digest(executable),buttons:[]}
  assert.deepEqual(readdirSync(home),[])
  const app=await launch({home,port,executable,cwd:dir})
  const ui=app.main
  const rpc=method=>ui.eval("import('./protocol.js').then(m=>m.request("+JSON.stringify(method)+",{}))")
  const click=async selector=>{
    const el=q(selector)
    await ui.wait(el+'?.getClientRects().length && !'+el+'.disabled && !'+el+'.closest("[inert]")')
    await ui.eval(el+'.click();true')
  }
  const button=id=>click(role(id))
  async function install(name,file,hash){
    await button('updates')
    await ui.wait('!!'+q(role('updates-choose'))+' && !'+q('.updates-body')+'.inert')
    const dom=await ui.send('DOM.getDocument')
    const picker=await ui.send('DOM.querySelector',{nodeId:dom.result.root.nodeId,selector:role('updates-file')})
    await ui.send('DOM.setFileInputFiles',{nodeId:picker.result.nodeId,files:[file]})
    await ui.wait('!!'+q(role('updates-trust')))
    assert.equal(await ui.eval(q(role('updates-trust'))+'.checked'),false)
    const preview=await ui.eval(q('.updates-body')+'.textContent')
    assert.ok(preview.includes(hash)&&preview.includes(name),preview)
    await button('updates-confirm')
    await ui.wait('!!'+q(row(name)+role('updates-enable'))+' && !'+q('.updates-body')+'.inert')
    const installed=(await rpc('updates.status')).plugins.find(p=>p.name===name)
    assert.equal(installed.enabled,false)
    if(name==='task-meter'){
      record.stamp=installed.stamp
      record.zip=hash
      assert.equal(installed.version,'1.0.1')
      assert.equal(installed.displayName,title)
      const doc=JSON.parse(readFileSync(path.join(home,'plugins',name,'plugin.json')))
      assert.deepEqual(doc.extensions['local.rmt.workbench'].frontend.permissions,['tasks.summary'])
      assert.equal(await ui.eval(meters+'.length'),0)
      record.buttons.push(0)
    }
    await toggle(name,true)
  }
  async function toggle(name,enable){
    await click(row(name)+role(enable?'updates-enable':'updates-disable'))
    if(enable&&name==='plugin-agent'){
      await button('updates-allow-frontend')
      await button('updates-allow-service')
    }
    if(enable)await button('updates-confirm')
    await ui.wait('!!'+q(row(name)+role(enable?'updates-disable':'updates-enable'))+' && !'+q('.updates-body')+'.inert')
    await button('updates-close')
    if(name==='task-meter'){
      await ui.wait(meters+'.length==='+Number(enable))
      record.buttons.push(await ui.eval(meters+'.length'))
      if(enable){
        const prompt=app.reviews.at(-1)
        assert.equal(prompt.kind,'enable')
        assert.ok(prompt.text.includes(record.stamp)&&prompt.text.includes('所有来源的任务摘要'))
        assert.doesNotMatch(prompt.text,/控制可见任务/)
        record.review=prompt.text
      }
    }
  }
  async function observe(n){
    await ui.wait(meters+'.length===1 && '+meters+'[0].getClientRects().length && '+meters+'[0].textContent==="进行中 '+n+'"')
    evidence.counts.push(await ui.eval(meters+'[0].textContent'))
  }
  try{
    record.version=(await rpc('updates.settings')).host
    assert.ok(record.version)
    if(await ui.eval('document.body.classList.contains("collapsed")'))await button('sidebar-toggle')
    if(withTasks)await ui.wait('!!'+q('[data-task-center]'))
    if(label==='hidden'){
      const hidden=path.join(project,'hidden.zip')
      evidence.hidden=digest(hidden)
      await install('task-meter',hidden,evidence.hidden)
      await ui.wait(meters+'[0]?.hidden===true')
      await (await import('./agent-project.mjs')).verifyTimers(ui,meters,true)
      return
    }
    if(withTasks&&builtin){
      const {develop}=await import('./agent-project.mjs')
      const archive=path.resolve('dist/plugin-agent-1.1.0.zip')
      evidence.agent=digest(archive)
      await install('plugin-agent',archive,evidence.agent)
      await develop({ui,zip,run,trial,evidence,installControl:async()=>{
        await ui.eval("document.querySelector('.workspace-tabs button').click();true")
        evidence.zip=digest(zip)
        await install('task-meter',zip,evidence.zip)
        await ui.workspace('plugin-agent')
      },disable:async()=>{
        await ui.eval("document.querySelector('.workspace-tabs button').click();true")
        await button('updates')
        await toggle('plugin-agent',false)
      }})
      const installed=(await rpc('updates.status')).plugins.find(p=>p.name==='task-meter')
      assert.equal(installed.stamp,record.stamp)
      assert.equal(installed.enabled,true)
      assert.equal(installed.version,'1.0.1')
      assert.equal(await ui.eval(meters+'[0].textContent'),'进行中 0')
    }else await install('task-meter',zip,evidence.zip)
    if(!withTasks){
      for(const enable of [false,true]){
        await button('updates')
        await toggle('task-meter',enable)
      }
      assert.deepEqual(record.buttons,[0,1,0,1])
    }else{
      if(builtin)await (await import('./agent-project.mjs')).verifyTimers(ui,meters)
      await install('task-demo',demo,evidence.demo)
      await until('task-demo ready',async()=>(await rpc('tools.catalog')).tools.some(t=>t.plugin==='task-demo'&&t.rawName==='start_demo'))
      await observe(0)
      await button('extensions')
      await click(role('extension-open')+'[data-plugin="task-demo"][data-view="demo"]')
      await click('#extension-page '+role('widget-run'))
      await observe(2)
      await click('[data-task-center]')
      const jobs=await until('two running timers',async()=>{
        const {active}=await rpc('tasks.snapshot')
        if(active.length===2&&active.every(t=>t.source==='plugin:task-demo'&&t.step>=2))return active
      })
      const [a,b]=jobs.map(t=>t.id)
      assert.notEqual(a,b)
      const task=id=>'.task-row[data-task-id="'+id+'"]'
      await click('.task-active '+task(a)+' '+role('task-stop'))
      await ui.wait(q('.task-history '+task(a))+'?.dataset.state==="stopped"')
      assert.deepEqual((await rpc('tasks.snapshot')).active.map(t=>t.id),[b])
      await observe(1)
      await ui.wait(q('.task-history '+task(b))+'?.dataset.state==="success"',{timeout:45000})
      await observe(0)
      const {recent,active}=await rpc('tasks.snapshot')
      assert.deepEqual(active,[])
      evidence.tasks=[a,b].map(id=>{
        const matches=recent.filter(t=>t.id===id)
        assert.equal(matches.length,1)
        const {state,result}=matches[0]
        return {id,state,result}
      })
      assert.deepEqual(evidence.tasks.map(t=>t.state),['stopped','success'])
      assert.equal(evidence.tasks[1].result,'已完成 30 步')
      await button('task-close')
    }
    evidence.installs.push(record)
    console.log('PASS',record,evidence.counts)
  }catch(error){
    console.error(await ui.eval('document.body.innerText.slice(-900)').catch(()=>''),app.logs)
    throw error
  }finally{await app.close()}
}

try{
  for(const file of ['plugins/task-meter/plugin.json','macros/library.json','permissions.json','triggers.json']){
    const target=path.join(control,file)
    mkdirSync(path.dirname(target),{recursive:true})
    writeFileSync(target,JSON.stringify({sample:file}))
  }
  evidence.before=snapshot()
  mkdirSync(kit)
  execFileSync('tar.exe',['-xf',archive,'-C',kit],opts)
  evidence.versions={kit:'1.5.0',demo:JSON.parse(readFileSync(path.join(kit,'examples/task-demo/plugin.json'))).version}
  for(const name of ['rmt-workbench-ui','rmt-task-center']){
    const data=execFileSync('tar.exe',['-xOf',path.join(source,'plugins',name+'.zip'),'plugin.json'],opts)
    evidence.versions[name]=JSON.parse(data).version
  }
  if(builtin)mkdirSync(project)
  else{
    const agent=(...args)=>JSON.parse(run('--json',...args))
    assert.equal(agent('init',project,'tasks').status,'created')
    evidence.catalog=agent('capabilities',project)
    assert.equal(evidence.catalog.plugins[0].dependencies[0].status,'missing')
    const manifest=path.join(project,'plugin.json')
    const doc=JSON.parse(readFileSync(manifest))
    await trial(project,()=>{
      doc.displayName=title
      doc.version='1.0.1'
      writeFileSync(manifest,JSON.stringify(doc,null,2))
    })
    evidence.check=agent('check',project)
    assert.equal(evidence.check.status,'checked')
    assert.notEqual(evidence.trials[0].inputs[0].revision,evidence.check.project.revision)
    assert.deepEqual(evidence.trials[1].inputs[0],evidence.check.project)
    assert.deepEqual(evidence.check.permissions,['tasks.summary'])
    const packed=agent('pack',project)
    assert.deepEqual(packed.project,evidence.check.project)
    assert.equal(packed.sha256,digest(zip))
    evidence.zip=digest(zip)
    await trial(zip)
    assert.equal(evidence.trials[2].inputs[0].revision,evidence.zip)
  }
  execFileSync('tar.exe',['-a','-cf',demo,'--','plugin.json','mcp.json','server.mjs','plugin.mjs','tasks.mjs'],
    {...opts,cwd:path.join(kit,'examples/task-demo')})
  evidence.demo=digest(demo)
  await receive('test',9672,true)
  await receive('recipient',9673,false)
  if(builtin)await receive('hidden',9674,false)
  assert.notEqual(evidence.installs[0].stamp,evidence.installs[1].stamp)
  assert.equal(digest(zip),evidence.zip)
  evidence.after=snapshot()
  assert.deepEqual(evidence.after,evidence.before)
  const output=path.resolve(builtin?'dist/agent-delivery':'dist/task-delivery')
  mkdirSync(output,{recursive:true})
  copyFileSync(zip,path.join(output,path.basename(zip)))
  writeFileSync(path.join(output,'evidence.json'),JSON.stringify(evidence,null,2)+'\n')
  console.log('PASS delivery',evidence.zip,evidence.tasks)
}finally{
  rmSync(base,{recursive:true,force:true,maxRetries:10,retryDelay:300})
}
