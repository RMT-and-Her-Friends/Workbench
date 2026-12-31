import assert from 'node:assert/strict'
import {execFileSync,spawnSync} from 'node:child_process'
import {copyFileSync,mkdirSync,mkdtempSync,readdirSync,readFileSync,rmSync,writeFileSync} from 'node:fs'
import {tmpdir} from 'node:os'
import path from 'node:path'
import '../../tools/build-plugin-kit.mjs'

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
try{
  mkdirSync(kit)
  tar('-xf','dist/rmt-plugin-kit-1.2.0.zip','-C',kit)
  assert.match(run('docs','tasks.summary'),/跨来源/)
  for(const name of ['counter','note','blank','tasks','task-demo'])
    run('check','kit/examples/'+name)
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
