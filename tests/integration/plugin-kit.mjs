import assert from 'node:assert/strict'
import {execFileSync,spawnSync} from 'node:child_process'
import {copyFileSync,mkdirSync,mkdtempSync,readdirSync,readFileSync,rmSync,writeFileSync} from 'node:fs'
import {tmpdir} from 'node:os'
import path from 'node:path'
import '../../tools/build-plugin-kit.mjs'
import {pathToFileURL} from 'node:url'

const temp=mkdtempSync(path.join(tmpdir(),'rmt-kit-test-'))
const kit=path.join(temp,'kit'),project=path.join(temp,'我的项目')
const cli=path.join(kit,'rmt.mjs')
const options={encoding:'utf8',windowsHide:true}
const run=(...args)=>execFileSync(process.execPath,[cli,...args],{...options,cwd:temp})
const tar=(...args)=>execFileSync('tar.exe',args,options)
const read=file=>JSON.parse(readFileSync(file,'utf8'))
const save=(file,doc)=>writeFileSync(file,JSON.stringify(doc,null,2)+'\n')
function fails(folder,field){
  const r=spawnSync(process.execPath,[cli,'check',folder],{...options,cwd:temp})
  assert.equal(r.status,1)
  assert.ok(r.stderr.includes(field),r.stderr)
}
function verifyTool(){
  const dir=path.join(temp,'离线工具')
  const machine=(...args)=>JSON.parse(run('--json',...args))
  run('init',dir,'tool')
  const spec=path.join(dir,'plugin.json'),mcp=path.join(dir,'mcp.json')
  const entry=path.join(dir,'main.mjs')
  const original=readFileSync(entry,'utf8')
  const declared=read(spec),config=read(mcp)
  const files=['LICENSE','main.mjs','mcp.json','plugin.json','plugin.mjs','rmt-tool.mjs','tasks.mjs']
  for(const name of ['.env','private.json','other.mjs','debug.log'])writeFileSync(path.join(dir,name),'SECRET')
  const check=machine('check',dir)
  assert.equal(check.status,'checked')
  assert.equal(check.execution,'notRun')
  assert.deepEqual(check.tools,[{id:'unique_lines',status:'unauthorized'}])
  assert.equal(machine('capabilities',dir).plugins[0].status,'unauthorized')
  const result=machine('pack',dir)
  assert.deepEqual(result.project,check.project)
  const zip=path.join(dir,result.file)
  assert.deepEqual(tar('-tf',zip).trim().split(/\r?\n/).sort(),files)
  assert.equal(tar('-xOf',zip,'main.mjs'),original)
  // A non-UI consumer uses the same protocol and tool id across implementations.
  const invoke=index=>{
    const folder=path.join(temp,'call-'+index)
    mkdirSync(folder)
    tar('-xf',zip,'-C',folder)
    const request={id:1,method:'tools/call',params:{name:'unique_lines',arguments:{text:'甲\n乙\n甲'}}}
    const messages=[
      {id:0,method:'initialize',params:{protocolVersion:'2025-11-25',capabilities:{},clientInfo:{name:'test',version:'1.0.0'}}},
      {method:'notifications/initialized'},{id:2,method:'tools/list'},request
    ]
    const input=messages.map(m=>JSON.stringify({jsonrpc:'2.0',...m})).join('\n')+'\n'
    const output=execFileSync(process.execPath,['rmt-tool.mjs'],{...options,cwd:folder,input,timeout:5000})
    const [hello,list,call]=output.trim().split(/\r?\n/).map(line=>JSON.parse(line))
    assert.equal(hello.result.serverInfo.name,declared.name)
    assert.deepEqual(list.result.tools,declared.extensions['local.rmt.workbench'].contributes.tools)
    assert.equal(call.id,request.id)
    assert.equal(call.result.content[0].text,'甲\n乙')
  }
  invoke(1)
  const ext=declared.extensions['local.rmt.workbench']
  ext.views.clean.blocks[0].tool='local/not_declared'
  save(spec,declared)
  fails(dir,'views.clean.blocks')
  delete ext.views
  delete ext.requires.capabilities
  save(spec,declared)
  writeFileSync(entry,"export function activate(ctx){ctx.tools.register('unique_lines',({text})=>text.split(/\\r\\n?|\\n/).map(s=>s.trim()).filter((s,i,a)=>s&&a.indexOf(s)===i).join('\\n'))}")
  const standalone=machine('pack',dir)
  assert.notEqual(standalone.project.revision,result.project.revision)
  invoke(2)
  writeFileSync(entry,"throw Error('must not run during check')\n"+original)
  assert.equal(machine('check',dir).status,'checked')
  assert.notEqual(machine('check',dir).project.revision,standalone.project.revision)
  writeFileSync(entry,"import {basename} from 'node:path'\n"+original)
  assert.equal(machine('check',dir).status,'checked')
  writeFileSync(entry,"import './other.mjs'\n"+original)
  fails(dir,'other.mjs')
  writeFileSync(entry,"export const unrelated=0")
  fails(dir,'activate')
  writeFileSync(entry,original)
  const blocked=()=>{
    const p=spawnSync(process.execPath,[cli,'--json','pack',dir],options)
    assert.equal(p.status,2)
    assert.equal(JSON.parse(p.stdout).status,'blocked')
    assert.doesNotMatch(p.stdout,/SECRET/)
  }
  for(const change of [{env:{KEY:'SECRET'}},{args:['${PLUGIN_ROOT}/rmt-tool.mjs','--extra']},{command:'other'}]){
    const next=structuredClone(config)
    Object.assign(next.mcpServers.local,change)
    save(mcp,next)
    blocked()
  }
  save(mcp,config)
  delete ext.contributes
  save(spec,declared)
  assert.equal(machine('capabilities',dir).plugins[0].discovery,'unknown')
  assert.equal(machine('check',dir).discovery,'unknown')
  blocked()
  console.log('PASS offline tool ZIP, two implementations, no UI or execution during checks')
}

async function verifyAgent(){
  const {outcome}=await import(pathToFileURL(path.join(kit,'agent.mjs')))
  assert.match(readFileSync(path.join(kit,'SKILL.md'),'utf8'),/plugin\.d\.ts/)
  const agent=(...args)=>JSON.parse(run('--json',...args))
  const selected='kit/examples/tasks'
  const single=agent('capabilities',selected)
  assert.equal(single.plugins.length,1)
  assert.equal(single.plugins[0].status,'available')
  assert.deepEqual(single.plugins[0].views,['titlebar'])
  assert.equal(single.plugins[0].dependencies[0].status,'missing')
  assert.deepEqual(single.access,{uiContent:'unauthorized',screenshot:'unauthorized',externalTransfer:'unauthorized'})
  const demo=agent('capabilities','kit/examples/task-demo').plugins[0]
  assert.deepEqual(demo.tools,[{id:'start_demo',status:'unauthorized'}])
  assert.ok(demo.views.includes('workbench.page'))
  const provider=path.join(temp,'provider')
  agent('init',provider,'counter')
  const file=path.join(provider,'plugin.json'),service=read(file)
  service.displayName='SECRET_BODY'
  const frontend=service.extensions['local.rmt.workbench'].frontend
  frontend.provides={'tasks.navigation':1}
  save(file,service)
  const query=()=>agent('capabilities',selected,provider)
  assert.equal(query().plugins[0].dependencies[0].status,'unbound')
  assert.ok(!JSON.stringify(query()).includes('SECRET_BODY'))
  frontend.permissions.push('process.run')
  save(file,service)
  assert.equal(query().plugins[0].dependencies[0].status,'unauthorized')
  frontend.provides['tasks.navigation']=2
  save(file,service)
  assert.equal(query().plugins[0].dependencies[0].status,'missing')
  writeFileSync(path.join(provider,'main.js'),'SECRET_CREDENTIAL !!!')
  const failure=spawnSync(process.execPath,[cli,'--json','check',provider],options)
  assert.equal(failure.status,2)
  const blocked=JSON.parse(failure.stdout)
  assert.equal(blocked.phase,'check')
  assert.equal(blocked.project.name,service.name)
  assert.equal(blocked.project.partial,true)
  assert.match(blocked.project.revision,/^[a-f0-9]{64}$/)
  assert.equal(failure.stderr,'')
  assert.doesNotMatch(failure.stdout,/SECRET|provider/)
  assert.equal(outcome({stage:'受阻',detail:'加载超时'}).status,'unknown')
  assert.equal(outcome({stage:'激活失败'}).phase,'activate')
  assert.equal(outcome({stage:'加载失败'}).phase,'load')
}
try{
  mkdirSync(kit)
  tar('-xf','dist/rmt-plugin-kit-1.5.0.zip','-C',kit)
  assert.match(run('docs','tasks.summary'),/跨来源/)
  for(const name of ['counter','note','blank','tasks','task-demo'])
    run('check','kit/examples/'+name)
  await verifyAgent()
  verifyTool()
  run('init','typed-project','typed')
  for(const file of ['src/main.ts','assets/books.json','services/books.ts','ui/components.ts','tests/package.mjs','plugin.d.ts','package-lock.json'])
    assert.ok(readFileSync(path.join(temp,'typed-project',file)).length)
  run('init','custom-page','custom')
  assert.deepEqual(JSON.parse(run('check','custom-page')).permissions,['workspace'])
  const blank=path.join(kit,'examples','blank')
  const workspace=read(path.join(blank,'plugin.json'))
  workspace.extensions['local.rmt.workbench'].frontend.workspace.title=''
  save(path.join(blank,'plugin.json'),workspace)
  fails(blank,'frontend.workspace.title')
  run('init',project)
  assert.deepEqual(readdirSync(project).sort(),['main.js','plugin.json'])
  const manifest=path.join(project,'plugin.json')
  const doc=read(manifest),ext=doc.extensions['local.rmt.workbench']
  doc.displayName='我的任务计数'
  doc.version='1.0.1'
  save(manifest,doc)
  for(const file of ['.env','credentials.json','test.js','debug.log','style.css'])writeFileSync(path.join(project,file),'fixture')
  mkdirSync(path.join(project,'.git'))
  writeFileSync(path.join(project,'.git','config'),'fixture')
  assert.deepEqual(JSON.parse(run('check',project)).permissions,['tasks.summary'])
  execFileSync(process.execPath,[cli,'pack'],{...options,cwd:project})
  const zip=path.join(project,'task-meter-1.0.1.zip')
  assert.deepEqual(tar('-tf',zip).trim().split(/\r?\n/).sort(),['main.js','plugin.json'])
  assert.deepEqual(JSON.parse(tar('-xOf',zip,'plugin.json')),doc)
  const result=execFileSync('cargo',['test','--locked','-p','rmt-workbench','--bin','rmt-workbench',
    'standalone_task_meter_zip','--','--ignored','--nocapture'],{...options,env:{...process.env,RMT_TEST_METER_ZIP:zip}})
  console.log(result)
  assert.match(result,/1 passed; 0 failed/)
  copyFileSync(zip,'dist/task-meter-1.0.1.zip')

  for(const [field,value] of [['commands',[{}]],['menus',['a','a']],['modules',['missing.js']],['permissions',[]]]){
    const clone=structuredClone(doc)
    clone.extensions['local.rmt.workbench'].frontend[field]=value
    save(manifest,clone)
    fails(project,field)
  }
  ext.frontend.commands=[{id:'tasks.open'}]
  ext.frontend.menus=['tasks.toolbar']
  ext.runtimeService={api:1,provides:{echo:1},script:'server.mjs'}
  save(manifest,doc)
  fails(project,'server.mjs')
  writeFileSync(path.join(project,'server.mjs'),'throw Error()')
  assert.deepEqual(JSON.parse(run('check',project)).services.runtime,{echo:1})
  writeFileSync(path.join(project,'main.js'),'// export function activate() {}')
  fails(project,'activate')
  const demo=path.join(kit,'examples','task-demo')
  const file=path.join(demo,'plugin.json'),sample=read(file)
  const definition=sample.extensions['local.rmt.workbench']
  definition.requires.capabilities.push('mcp.metadata.v1')
  const actions={'local/start_demo':{macro:true}}
  definition.toolMetadata={'local.rmt.actions.v1':actions}
  save(file,sample)
  assert.deepEqual(JSON.parse(run('check',demo)).macroActions,['local/start_demo'])
  actions['local/missing']={macro:true}
  save(file,sample)
  fails(demo,'local/missing')
  delete definition.contributes.tools[0].inputSchema
  save(file,sample)
  fails(demo,'contributes.tools[0]')
  console.log('PASS 独立工具包、贡献诊断、交付文件与隔离安装')
}finally{
  rmSync(temp,{recursive:true,force:true})
}
