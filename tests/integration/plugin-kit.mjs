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

function verifyActions(){
  const old=path.join(temp,'原样标签'),next=path.join(temp,'紧凑标签')
  const machine=(...args)=>JSON.parse(run('--json',...args))
  const action='local/label'
  for(const [dir,kind,source] of [[old,'action','label-text'],[next,'action-alt','label-compact']]){
    run('init',dir,kind)
    const checked=machine('check',dir)
    assert.equal(checked.execution,'notRun')
    assert.deepEqual(checked.macroActions,[{id:action,status:'unauthorized'}])
    assert.deepEqual(machine('capabilities',dir).plugins[0].macroActions,checked.macroActions)
    const packed=machine('pack',dir)
    assert.deepEqual(packed.project,checked.project)
    const folder=path.join(temp,'run-'+kind)
    mkdirSync(folder)
    tar('-xf',path.join(dir,packed.file),'-C',folder)
    const request=text=>({jsonrpc:'2.0',id:1,method:'tools/call',params:{name:'label',arguments:{text,prefix:'题'}}})
    const invoke=text=>{
      const input=JSON.stringify(request(text))+'\n'
      return JSON.parse(execFileSync(process.execPath,['rmt-tool.mjs'],{...options,cwd:folder,input,timeout:5000})).result
    }
    const result=invoke(' 甲 ')
    assert.deepEqual(result.structuredContent,{value:dir===old?'题 甲 ':'题甲',source})
    assert.equal(result.content[0].text,result.structuredContent.value)
    assert.equal(!!invoke('甲'.repeat(81)).isError,dir===next)
  }
  const comparison=()=>machine('compare-actions',old,next)
  const receipt=comparison()
  assert.ok(receipt.sameContract)
  assert.deepEqual(receipt.changes,['provider','semantics','inputs','audiences'])
  const lines=run('compare-actions',old,next)
  for(const text of ['label-text 1.0.0','label-compact 1.1.0','保留','去掉','最长 120','最长 80','自动化、视图','原授权不随切换转移'])
    assert.ok(lines.includes(text),lines)
  const file=path.join(next,'plugin.json'),doc=read(file),ext=doc.extensions['local.rmt.workbench']
  const entry=ext.toolMetadata['local.rmt.actions.v1'][action]
  assert.deepEqual(ext.views.compare.blocks.filter(b=>b.type==='text').map(b=>b.text),lines.trim().split(/\r?\n/))
  for(const [field,value] of [['major',2],['id','text/other'],['publisher','other.lab']]){
    const original=entry.actionContract[field]
    entry.actionContract[field]=value
    save(file,doc)
    assert.equal(comparison().sameContract,false)
    entry.actionContract[field]=original
  }
  for(const [item,key,bad,hint] of [[entry.actionContract,'major',0,'actionContract'],
    [entry,'fieldOrder',['other'],'fieldOrder'],[ext.toolAudiences,action,['view'],'toolAudiences'],
    [ext.contributes.tools[0],'outputSchema',{type:'string'},'outputSchema']]){
    const original=item[key]
    item[key]=bad
    save(file,doc)
    fails(next,hint)
    item[key]=original
  }
  delete entry.actionContract
  save(file,doc)
  assert.equal(machine('check',next).status,'checked')
  const privateAction=spawnSync(process.execPath,[cli,'--json','compare-actions',old,next],options)
  assert.equal(privateAction.status,2)
  assert.equal(JSON.parse(privateAction.stdout).status,'blocked')
  console.log('PASS standalone action packages, output, limits, migration comparison and no implicit grants')
}

function verifyServices(){
  const provider=path.join(temp,'north'),client=path.join(temp,'left')
  run('init',provider,'service-provider')
  run('init',client,'service-client')
  const machine=(...args)=>JSON.parse(run('--json',...args))
  const config=path.join(provider,'plugin.json'),manifest=read(config)
  const {requires,runtimeService:service}=manifest.extensions['local.rmt.workbench']
  const example=read(path.join(kit,'examples','meter.json'))
  assert.deepEqual(service.contract,example.contract)
  const initial=machine('check',provider)
  assert.equal(initial.status,'checked')
  assert.equal(initial.execution,'notRun')
  const reference={id:'meter',version:1,publisher:'sample.lab',contractId:'meter'}
  assert.deepEqual(initial.contracts.provides,[{...reference,operations:[{name:'read',permissions:['meter.read']}]}])
  assert.deepEqual(machine('check',client).contracts.needs,[{...reference,operations:['read'],permissions:['meter.read']}])
  const dependency=(...providers)=>machine('capabilities',client,...providers).plugins[0].dependencies[0]
  assert.equal(dependency().status,'missing')
  assert.deepEqual(dependency(provider),{kind:'requiresServices',id:'meter',version:1,
    candidates:['meter-north'],status:'unauthorized',binding:'unknown'})
  for(const [dir,files] of [[provider,['LICENSE','main.mjs','plugin.json','server.mjs','service.mjs']],
    [client,['main.js','plugin.json']]]){
    writeFileSync(path.join(dir,'.env'),'PRIVATE')
    const pack=machine('pack',dir)
    assert.deepEqual(tar('-tf',path.join(dir,pack.file)).trim().split(/\r?\n/).sort(),files)
  }
  const second=path.join(temp,'south')
  run('init',second,'service-provider')
  manifest.name='meter-south'
  const alternate=path.join(second,'plugin.json')
  save(alternate,manifest)
  assert.deepEqual(dependency(provider,second).candidates,['meter-north','meter-south'])
  for(const [target,key,bad] of [[service.contract,'publisher','other.lab'],[service.contract,'contractId','other'],
    [service.provides,'meter',2],[service.contract,'operations',{other:{}}],
    [service.contract.operations.read,'requires',['meter.write']]]){
    const good=target[key]
    target[key]=bad
    save(alternate,manifest)
    assert.deepEqual(dependency(provider,second).candidates,['meter-north'])
    if(good===undefined)delete target[key]
    else target[key]=good
  }
  const entry=path.join(provider,'main.mjs'),source=readFileSync(entry,'utf8')
  writeFileSync(entry,"throw Error('must not run')\n"+source)
  assert.equal(machine('check',provider).execution,'notRun')
  writeFileSync(entry,"import './secret.mjs'\n"+source)
  fails(provider,'secret.mjs')
  writeFileSync(entry,source)
  const launcher=path.join(provider,'server.mjs'),sdkEntry=readFileSync(launcher,'utf8')
  writeFileSync(launcher,"import './private-implementation.mjs'\n")
  assert.equal(machine('check',provider).execution,'notRun')
  const custom=spawnSync(process.execPath,[cli,'--json','pack',provider],options)
  assert.equal(custom.status,2)
  assert.equal(JSON.parse(custom.stdout).phase,'pack')
  writeFileSync(launcher,sdkEntry)
  service.script='custom.mjs'
  save(config,manifest)
  fails(provider,'runtimeService.script')
  service.script='server.mjs'
  service.contract.requires=[]
  save(config,manifest)
  fails(provider,'contract.requires')
  service.contract.requires=['meter.read']
  service.contract.publisher='bad..name'
  save(config,manifest)
  fails(provider,'publisher')
  service.contract.publisher='sample.lab'
  delete requires.runtime
  save(config,manifest)
  fails(provider,'requires.runtime.node')
  console.log('PASS contract generation, explicit candidates, version, operation, permissions and delivery files')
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
  tar('-xf','dist/rmt-plugin-kit-1.7.0.zip','-C',kit)
  assert.match(run('docs','tasks.summary'),/跨来源/)
  for(const name of ['counter','note','blank','tasks','task-demo'])
    run('check','kit/examples/'+name)
  await verifyAgent()
  verifyTool()
  verifyActions()
  verifyServices()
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
